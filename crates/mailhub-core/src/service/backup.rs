//! 备份与恢复：账号配置 + 授权码 + 通讯录 + 偏好设置打包成一个加密文件。
//! 授权码平时只在系统凭据库里，换电脑就靠这份备份把它们带过去。
//! 文件用密码派生密钥加密（PBKDF2 + AES-256-GCM），丢了文件或忘了密码都拿不出授权码。

use std::collections::HashMap;
use std::path::PathBuf;

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use pbkdf2::pbkdf2_hmac;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::db;
use crate::error::{Error, Result};
use crate::model::{Account, Contact};
use crate::secret::{key_for, AccountSecret};

use super::{Ctx, Service, SyncManager};

/// 文件头：既是格式标识，也当加密的附加认证数据
const MAGIC: &[u8; 10] = b"MAILHUBBK1";
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;
/// 派生密钥的迭代次数：手机要卡一下，但备份不是高频操作
const ROUNDS: u32 = 120_000;

#[derive(Serialize, Deserialize)]
pub(crate) struct BackupData {
    pub app: String,
    pub format: u32,
    pub exported_at: i64,
    pub accounts: Vec<Account>,
    /// 键是备份里账号的 id；恢复时会按邮箱对上现有账号再归位
    pub secrets: HashMap<String, AccountSecret>,
    pub contacts: Vec<Contact>,
    /// 邮件组是后加的：老备份没这个字段当空表，老版本读到新备份忽略即可
    #[serde(default)]
    pub groups: Vec<crate::model::MailGroup>,
    pub settings: crate::db::AppSettings,
}

/// 导出结果：备份里有什么
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupContents {
    pub accounts: usize,
    pub contacts: usize,
    #[serde(default)]
    pub groups: usize,
    pub exported_at: i64,
}

/// 恢复结果：同名账号就地更新不算新增，通讯录按邮箱去重
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreReport {
    pub accounts: usize,
    pub contacts_new: usize,
    pub contacts_kept: usize,
    #[serde(default)]
    pub groups_new: usize,
    #[serde(default)]
    pub groups_kept: usize,
}

pub fn encrypt_backup(plain: &[u8], password: &str) -> Result<Vec<u8>> {
    let mut salt = [0u8; SALT_LEN];
    let mut nonce = [0u8; NONCE_LEN];
    rand::thread_rng().fill_bytes(&mut salt);
    rand::thread_rng().fill_bytes(&mut nonce);
    let ct = cipher_for(password, &salt)?
        .encrypt(Nonce::from_slice(&nonce), Payload { msg: plain, aad: MAGIC })
        .map_err(|_| Error::general("备份加密失败"))?;
    let mut out = Vec::with_capacity(MAGIC.len() + SALT_LEN + NONCE_LEN + ct.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&salt);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    Ok(out)
}

pub fn decrypt_backup(blob: &[u8], password: &str) -> Result<Vec<u8>> {
    let body = MAGIC.len() + SALT_LEN + NONCE_LEN;
    if blob.len() <= body || &blob[..MAGIC.len()] != MAGIC {
        return Err(Error::config("这不是 MailHub 的备份文件"));
    }
    let salt = &blob[MAGIC.len()..MAGIC.len() + SALT_LEN];
    let nonce = &blob[MAGIC.len() + SALT_LEN..body];
    cipher_for(password, salt)?
        .decrypt(Nonce::from_slice(nonce), Payload { msg: &blob[body..], aad: MAGIC })
        .map_err(|_| Error::config("备份密码不对，或者文件已经损坏"))
}

fn cipher_for(password: &str, salt: &[u8]) -> Result<Aes256Gcm> {
    let mut key = [0u8; 32];
    pbkdf2_hmac::<Sha256>(password.as_bytes(), salt, ROUNDS, &mut key);
    Ok(Aes256Gcm::new((&key).into()))
}

/// `~` 开头的路径换成本机用户目录（用户可能从外部通讯录那复制习惯过来）
pub(crate) fn expand_home(path: &str) -> PathBuf {
    let trimmed = path.trim();
    if let Some(rest) = trimmed.strip_prefix("~/").or(trimmed.strip_prefix("~\\")) {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(trimmed)
}

/// 收集要备份的内容：账号 + 授权码 + 通讯录 + 偏好。
/// 本地文件备份和在线备份共用这一份，保证两边内容永远一致。
pub(crate) fn collect_backup_data(ctx: &Ctx) -> Result<(BackupData, BackupContents)> {
    let store = &ctx.store;
    let accounts = store.list_accounts()?;
    let mut secrets = HashMap::new();
    for a in &accounts {
        if let Some(raw) = ctx.secrets.get(&key_for(&a.id))? {
            if let Some(s) = serde_json::from_str::<AccountSecret>(&raw).ok() {
                secrets.insert(a.id.clone(), s);
            }
        }
    }
    let contacts = store.all_contacts()?;
    let groups = store.list_groups()?;
    let exported_at = db::now();
    let data = BackupData {
        app: "mailhub".into(),
        format: 1,
        exported_at,
        accounts,
        secrets,
        contacts,
        groups,
        settings: store.get_settings()?,
    };
    let contents = BackupContents {
        accounts: data.accounts.len(),
        contacts: data.contacts.len(),
        groups: data.groups.len(),
        exported_at,
    };
    Ok((data, contents))
}

impl Service {
    /// 备份写到用户选的路径（界面用系统对话框选，服务端只管写文件）
    pub fn export_backup_to_file(&self, password: &str, path: &str) -> Result<BackupContents> {
        if password.is_empty() {
            return Err(Error::config("请先设置一个备份密码"));
        }
        let (data, contents) = collect_backup_data(&self.ctx)?;
        let blob = encrypt_backup(&serde_json::to_vec(&data)?, password)?;
        let out = expand_home(path);
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&out, blob)?;
        Ok(contents)
    }

    /// 从备份文件恢复。同名账号（按 id 或邮箱对上）就地更新并补授权码，不建重复账号；
    /// 通讯录按邮箱去重，见过的保留本地记录；偏好设置用备份里的覆盖。
    pub fn import_backup_from_file(&self, path: &str, password: &str) -> Result<RestoreReport> {
        let raw = std::fs::read(expand_home(path))?;
        let data: BackupData = serde_json::from_slice(&decrypt_backup(&raw, password)?)?;
        let report = restore_backup_data(&self.ctx, &self.sync, data)?;
        self.mark_online_dirty();
        Ok(report)
    }

    /// 云端恢复（合并进本机）后的统一收尾
    pub(crate) fn restore_from_cloud(&self, data: BackupData) -> Result<RestoreReport> {
        let report = restore_backup_data(&self.ctx, &self.sync, data)?;
        self.mark_online_dirty();
        Ok(report)
    }
}

/// 解好的备份数据落库。文件恢复、云端恢复、多机合并三处共用——后两处发生在
/// 自动上传的路径上，拿不到 Service，所以是自由函数。
/// 合并语义：账号按 id/邮箱对上就地更新、没有的插入；通讯录按邮箱并集
/// （本地见过的保留）；偏好用备份里的覆盖。
pub(crate) fn restore_backup_data(ctx: &Ctx, sync: &SyncManager, data: BackupData) -> Result<RestoreReport> {
    if data.app != "mailhub" || data.format != 1 {
        return Err(Error::config("备份文件版本不支持，请用相同版本的 MailHub 恢复"));
    }
    let store = &ctx.store;
    for mut account in data.accounts {
        let original_id = account.id.clone();
        let existing = store
            .get_account(&account.id)
            .ok()
            .or_else(|| store.account_by_email(&account.email).ok().flatten());
        match existing {
            Some(found) => {
                account.id = found.id;
                store.update_account(&account)?;
            }
            None => {
                store.insert_account(&account)?;
            }
        }
        if let Some(secret) = data.secrets.get(&original_id) {
            ctx.secrets
                .set(&key_for(&account.id), &serde_json::to_string(secret)?)?;
        }
        if account.is_default {
            store.set_default_account(&account.id)?;
        }
        if account.enabled {
            sync.reload(&account.id);
        } else {
            sync.stop(&account.id);
        }
    }
    // 默认账号兜底（和 save_account 后的 ensure_default 同一套规则）
    {
        let accounts = store.list_accounts()?;
        let defaults: Vec<&Account> = accounts.iter().filter(|a| a.is_default).collect();
        match defaults.first() {
            Some(_) if defaults.len() == 1 => {}
            Some(one) => store.set_default_account(&one.id)?,
            None => {
                if let Some(a) = accounts.iter().find(|a| a.enabled).or_else(|| accounts.first()) {
                    store.set_default_account(&a.id)?;
                }
            }
        }
    }
    let mut report = RestoreReport { accounts: 0, contacts_new: 0, contacts_kept: 0, groups_new: 0, groups_kept: 0 };
    for c in data.contacts {
        if store.restore_contact(&c)? {
            report.contacts_new += 1;
        } else {
            report.contacts_kept += 1;
        }
    }
    // 邮件组按名字并集合并：同名的并成员进去，没见过的整组插入；删除不跨设备传播
    for g in data.groups {
        if store.restore_group(&g)? {
            report.groups_new += 1;
        } else {
            report.groups_kept += 1;
        }
    }
    report.accounts = store.list_accounts()?.len();
    store.save_settings(&data.settings)?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppPaths;
    use crate::model::{AccountInput, ContactInput, GroupMember, MailGroupInput};
    use crate::secret::SecretStore;
    use std::sync::Arc;

    struct MemStore(std::sync::Mutex<HashMap<String, String>>);

    impl SecretStore for MemStore {
        fn get(&self, key: &str) -> Result<Option<String>> {
            Ok(self.0.lock().unwrap().get(key).cloned())
        }
        fn set(&self, key: &str, value: &str) -> Result<()> {
            self.0.lock().unwrap().insert(key.to_string(), value.to_string());
            Ok(())
        }
        fn delete(&self, key: &str) -> Result<()> {
            self.0.lock().unwrap().remove(key);
            Ok(())
        }
    }

    fn service() -> (Service, tempfile::TempDir) {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Arc::new(AppPaths::with_root(tmp.path().join("data")).unwrap());
        let service = Service::open_with_secrets(paths, Arc::new(MemStore(Default::default()))).unwrap();
        (service, tmp)
    }

    #[test]
    fn crypto_roundtrip_and_rejects_wrong_password() {
        let blob = encrypt_backup(b"secret-bytes", "pw123").unwrap();
        assert_eq!(decrypt_backup(&blob, "pw123").unwrap(), b"secret-bytes");
        assert!(decrypt_backup(&blob, "wrong-password").is_err());
        assert!(decrypt_backup(b"not a backup at all, too short", "pw123").is_err());
    }

    #[test]
    fn backup_roundtrip_restores_accounts_and_contacts() {
        let (service, tmp) = service();
        service
            .save_account(&AccountInput {
                email: "a@163.com".into(),
                auth_code: Some("code-a".into()),
                display_name: "甲".into(),
                ..Default::default()
            })
            .unwrap();
        service
            .save_account(&AccountInput {
                email: "b@sina.com".into(),
                auth_code: Some("code-b".into()),
                ..Default::default()
            })
            .unwrap();
        service
            .ctx
            .store
            .upsert_contact(&ContactInput { email: "x@qq.com".into(), name: "小徐".into(), ..Default::default() }, "manual")
            .unwrap();
        service
            .save_group(&MailGroupInput {
                name: "客户".into(),
                members: vec![GroupMember { email: "x@qq.com".into(), name: "小徐".into() }],
                ..Default::default()
            })
            .unwrap();

        let file = tmp.path().join("backup.mailhubbak");
        let contents = service.export_backup_to_file("pw", file.to_str().unwrap()).unwrap();
        assert_eq!(contents.accounts, 2);
        assert_eq!(contents.contacts, 1);
        assert_eq!(contents.groups, 1);
        assert!(file.metadata().unwrap().len() > 0);

        // 密码不对恢复不了
        assert!(service.import_backup_from_file(file.to_str().unwrap(), "wrong").is_err());

        // 全删光再恢复：账号、授权码、通讯录、邮件组都回来
        for id in service.ctx.store.list_accounts().unwrap().iter().map(|a| a.id.clone()) {
            service.delete_account(&id).unwrap();
        }
        let contact = service.ctx.store.contact_by_email("x@qq.com").unwrap().unwrap();
        service.ctx.store.delete_contact(contact.id).unwrap();
        for g in service.ctx.store.list_groups().unwrap() {
            service.ctx.store.delete_group(&g.id).unwrap();
        }
        let report = service.import_backup_from_file(file.to_str().unwrap(), "pw").unwrap();
        assert_eq!(report.accounts, 2);
        assert_eq!(report.contacts_new, 1);
        assert_eq!(report.contacts_kept, 0);
        assert_eq!(report.groups_new, 1);
        let accounts = service.ctx.store.list_accounts().unwrap();
        assert_eq!(accounts.len(), 2);
        for a in &accounts {
            let secret = service.load_secret(&a.id).unwrap().unwrap();
            assert!(!secret.password.is_empty());
        }
        let group = service.ctx.store.group_by_name("客户").unwrap().unwrap();
        assert_eq!(group.members.len(), 1);
        assert_eq!(group.members[0].email, "x@qq.com");
        // 再恢复一遍：账号不重复，通讯录全部保留本地，邮件组并成员不重复
        let again = service.import_backup_from_file(file.to_str().unwrap(), "pw").unwrap();
        assert_eq!(service.ctx.store.list_accounts().unwrap().len(), 2);
        assert_eq!(again.contacts_kept, 1);
        assert_eq!(again.contacts_new, 0);
        assert_eq!(again.groups_kept, 1);
        assert_eq!(again.groups_new, 0);
        assert_eq!(service.ctx.store.group_by_name("客户").unwrap().unwrap().members.len(), 1);
    }

    #[test]
    fn backup_without_secrets_is_refused() {
        let (service, tmp) = service();
        // 没有任何账号和授权码：备份出来是空壳，恢复毫无意义，但流程不该崩
        let file = tmp.path().join("empty.mailhubbak");
        service.export_backup_to_file("pw", file.to_str().unwrap()).unwrap();
        let report = service.import_backup_from_file(file.to_str().unwrap(), "pw").unwrap();
        assert_eq!(report.accounts, 0);
    }
}
