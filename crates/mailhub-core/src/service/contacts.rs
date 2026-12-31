//! 通讯录（含和外部通讯录文件的双向同步）、统计、设置。
//!
//! 外部通讯录指 global-mail 那份所有项目共用的 contacts.json，
//! 格式是 `{"contacts": [{"name", "email", "note"}]}`。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::display_path;
use crate::error::{Error, Result};
use crate::model::*;
use crate::db::AppSettings;

use super::Service;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ContactSyncReport {
    pub path: String,
    /// 文件里的联系人总数
    pub total: usize,
    /// 新增或更新的条数
    pub imported: usize,
    /// 写到文件的条数（导出时）
    pub exported: usize,
}

#[derive(Deserialize, Default)]
struct ExternalContact {
    #[serde(default)]
    name: String,
    #[serde(default)]
    email: String,
    #[serde(default)]
    note: String,
}

impl Service {
    // ---------- 通讯录 ----------

    pub fn list_contacts(&self, search: Option<&str>, source: Option<&str>) -> Result<Vec<Contact>> {
        self.ctx().store.list_contacts(search, source)
    }

    pub fn get_contact(&self, id: i64) -> Result<Contact> {
        self.ctx().store.get_contact(id)
    }

    pub fn save_contact(&self, input: &ContactInput) -> Result<Contact> {
        // 改已有的保留原来源；新建的算手工添加
        let source = match input.id {
            Some(id) => self
                .ctx()
                .store
                .get_contact(id)
                .map(|c| c.source)
                .unwrap_or_else(|_| "manual".into()),
            None => "manual".into(),
        };
        let contact = self.ctx().store.upsert_contact(input, &source)?;
        self.mark_online_dirty();
        Ok(contact)
    }

    pub fn delete_contact(&self, id: i64) -> Result<()> {
        self.ctx().store.delete_contact(id)?;
        self.mark_online_dirty();
        Ok(())
    }

    /// 把自动收集的联系人转为正式联系人
    pub fn promote_contact(&self, id: i64) -> Result<()> {
        self.ctx().store.promote_contact(id)?;
        self.mark_online_dirty();
        Ok(())
    }

    /// 停用/启用联系人：停用后写信联想（快速检索）不再带出
    pub fn set_contact_enabled(&self, id: i64, enabled: bool) -> Result<()> {
        self.ctx().store.set_contact_enabled(id, enabled)?;
        self.mark_online_dirty();
        Ok(())
    }

    /// 按邮箱批量改标签（AI 分类用）。返回更新数和没找到的邮箱；标签传空串即清除。
    pub fn tag_contacts(&self, items: &[(String, String)]) -> Result<Value> {
        let mut updated = 0usize;
        let mut missing: Vec<String> = Vec::new();
        for (email, tag) in items {
            if email.trim().is_empty() {
                continue;
            }
            if self.ctx().store.set_contact_group_by_email(email, tag)? {
                updated += 1;
            } else {
                missing.push(email.trim().to_string());
            }
        }
        if updated > 0 {
            self.mark_online_dirty();
        }
        Ok(json!({ "updated": updated, "missing": missing }))
    }

    /// 写信时收件人输入框的联想
    pub fn suggest_contacts(&self, q: &str, limit: i64) -> Result<Vec<Contact>> {
        self.ctx().store.find_contacts(q, limit)
    }

    pub fn contact_counts(&self) -> Result<(i64, i64)> {
        self.ctx().store.contact_counts()
    }

    /// 批量导入（界面粘贴、MCP 传入）
    pub fn import_contacts(&self, list: Vec<ContactInput>, source: &str) -> Result<usize> {
        let mut n = 0;
        for c in list {
            if c.email.trim().is_empty() {
                continue;
            }
            self.ctx().store.upsert_contact(&c, source)?;
            n += 1;
        }
        if n > 0 {
            self.mark_online_dirty();
        }
        Ok(n)
    }

    /// 从外部通讯录文件导入到本地
    pub fn import_contacts_file(&self, path: Option<&str>) -> Result<ContactSyncReport> {
        let path = self.external_path(path)?;
        let (_, list) = read_external(&path)?;
        let total = list.len();
        let items: Vec<ContactInput> = list
            .into_iter()
            .map(|c| ContactInput {
                id: None,
                name: c.name,
                email: c.email,
                note: c.note,
                group: String::new(),
            })
            .collect();
        let imported = self.import_contacts(items, "import")?;
        Ok(ContactSyncReport {
            path: display_path(&path),
            total,
            imported,
            exported: 0,
        })
    }

    /// 把本地通讯录合并进外部文件：按邮箱对上就更新名字/备注，对不上就追加；
    /// 文件里原有的其它字段原样保留。自动收集的联系人默认不带出去。
    pub fn export_contacts(&self, path: Option<&str>, include_auto: bool) -> Result<ContactSyncReport> {
        let path = self.external_path(path)?;
        let (mut value, existing) = read_external(&path).unwrap_or((json!({ "contacts": [] }), Vec::new()));
        let was_array = value.is_array();
        let mut merged: Vec<Value> = existing
            .iter()
            .map(|c| json!({ "name": c.name, "email": c.email, "note": c.note }))
            .collect();
        if let Some(arr) = value.get("contacts").and_then(|c| c.as_array()) {
            // 文件里带着别的字段时，用文件里的完整对象打底
            merged = arr.clone();
        }

        let mut exported = 0;
        for c in self.ctx().store.list_contacts(None, None)? {
            if c.source == "auto" && !include_auto {
                continue;
            }
            let hit = merged.iter_mut().find(|v| {
                v.get("email")
                    .and_then(|e| e.as_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case(&c.email))
            });
            match hit {
                Some(v) => {
                    if let Some(o) = v.as_object_mut() {
                        if !c.name.is_empty() {
                            o.insert("name".into(), json!(c.name));
                        }
                        if !c.note.is_empty() && o.get("note").and_then(|n| n.as_str()).unwrap_or("").is_empty() {
                            o.insert("note".into(), json!(c.note));
                        }
                    }
                }
                None => merged.push(json!({ "name": c.name, "email": c.email, "note": c.note })),
            }
            exported += 1;
        }

        let out = if was_array {
            Value::Array(merged)
        } else {
            if !value.is_object() {
                value = json!({});
            }
            value["contacts"] = Value::Array(merged);
            value
        };
        let text = serde_json::to_string_pretty(&out)?;
        std::fs::write(&path, text + "\n")
            .map_err(|e| Error::general(format!("写入通讯录失败 {}: {e}", path.display())))?;
        Ok(ContactSyncReport {
            path: display_path(&path),
            total: merged_len(&out),
            imported: 0,
            exported,
        })
    }

    /// 外部通讯录文件：调用方指定的 → 设置里的 → 用户主目录下 global-mail 那份
    fn external_path(&self, path: Option<&str>) -> Result<PathBuf> {
        if let Some(p) = path.map(str::trim).filter(|p| !p.is_empty()) {
            return Ok(PathBuf::from(p));
        }
        let settings = self.ctx().store.get_settings()?;
        let configured = settings.external_contacts_path.trim();
        if !configured.is_empty() {
            return Ok(PathBuf::from(configured));
        }
        if let Some(home) = dirs::home_dir() {
            let p = home.join(".zcode").join("mail-contacts").join("contacts.json");
            if p.exists() {
                return Ok(p);
            }
        }
        Err(Error::config("没有指定外部通讯录文件，请在设置里填写它的路径"))
    }

    // ---------- 统计与设置 ----------

    pub fn stats(&self, days: u32, account_id: Option<&str>) -> Result<StatsReport> {
        self.ctx().store.stats(days.clamp(1, 3650), account_id)
    }

    pub fn get_settings(&self) -> Result<AppSettings> {
        self.ctx().store.get_settings()
    }

    pub fn save_settings(&self, s: AppSettings) -> Result<AppSettings> {
        self.ctx().store.save_settings(&s)?;
        self.mark_online_dirty();
        self.ctx().store.get_settings()
    }

    /// 局部更新设置：只动传入的字段，SQLite 事务里合并并给变更字段打时间戳
    pub fn patch_settings(&self, patch: crate::db::SettingsPatch) -> Result<AppSettings> {
        let saved = self.ctx().store.patch_settings(patch)?;
        self.mark_online_dirty();
        Ok(saved)
    }
}

/// 读外部通讯录文件：原始 JSON + 解析出的联系人。认 `{"contacts": [...]}`，也认直接的数组。
fn read_external(path: &Path) -> Result<(Value, Vec<ExternalContact>)> {
    let raw = std::fs::read_to_string(path)
        .map_err(|e| Error::general(format!("读取通讯录失败 {}: {e}", path.display())))?;
    let value: Value = serde_json::from_str(&raw)
        .map_err(|e| Error::general(format!("通讯录文件不是合法的 JSON {}: {e}", path.display())))?;
    let items: &[Value] = match &value {
        Value::Array(a) => a.as_slice(),
        Value::Object(_) => value
            .get("contacts")
            .and_then(|c| c.as_array())
            .map(|a| a.as_slice())
            .unwrap_or(&[]),
        _ => &[],
    };
    let contacts = items
        .iter()
        .filter_map(|v| serde_json::from_value::<ExternalContact>(v.clone()).ok())
        .collect();
    Ok((value, contacts))
}

fn merged_len(value: &Value) -> usize {
    match value {
        Value::Array(a) => a.len(),
        _ => value.get("contacts").and_then(|c| c.as_array()).map_or(0, |a| a.len()),
    }
}
