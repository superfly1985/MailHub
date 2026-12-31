//! HTTP 接口的具体处理函数：都很薄，只做参数转换，逻辑全在 [`Service`]。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{header, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::Error;
use crate::model::*;
use crate::db::AppSettings;
use crate::service::{BackupContents, BatchResult, MessagePage, RestoreReport, Service};
use crate::service::blocking;

use super::{encoded_filename, ok, query, Api, ApiError};

/// 各种简单 POST 请求的请求体，字段按需取用
#[derive(Deserialize, Default)]
pub struct Body {
    #[serde(default)]
    pub ids: Vec<i64>,
    #[serde(default)]
    pub id: Option<i64>,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub unread: Option<bool>,
    #[serde(default)]
    pub starred: Option<bool>,
    #[serde(default)]
    pub permanent: bool,
    pub to: Option<i64>,
    /// 停用/启用（联系人）
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub to_folder_id: Option<i64>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub include_auto: bool,
    /// 云端账号密码
    #[serde(default)]
    pub password: Option<String>,
    /// 更改存储目录时用户是否确认迁移历史数据
    #[serde(default)]
    pub migrate: Option<bool>,
    /// 云端账号：邀请码（服务器开启邀请制时）
    #[serde(default)]
    pub invite: Option<String>,
    /// 云端账号：用户名
    #[serde(default)]
    pub username: Option<String>,
    /// 云端账号：新密码
    #[serde(default)]
    pub new_password: Option<String>,
    /// 删除云端账号时是否连服务器上的账号一起删
    #[serde(default)]
    pub delete_cloud: bool,
    /// 本地虚拟文件夹
    #[serde(default)]
    pub folder_id: Option<i64>,
    #[serde(default)]
    pub add: bool,
    /// 应用规则
    #[serde(default)]
    pub rule_id: Option<i64>,
    #[serde(default)]
    pub preview: bool,
}

fn required<'a>(q: &'a HashMap<String, String>, key: &str) -> Result<&'a str, Error> {
    q.get(key)
        .map(|s| s.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::config(format!("缺少参数 {key}")))
}

fn flag(q: &HashMap<String, String>, key: &str) -> bool {
    matches!(q.get(key).map(|s| s.as_str()), Some("1") | Some("true"))
}

fn num<T: std::str::FromStr>(q: &HashMap<String, String>, key: &str) -> Option<T> {
    q.get(key).and_then(|s| s.parse().ok())
}

/// 路由表里没有的路径
pub async fn not_found(uri: Uri) -> Api<Value> {
    Err(ApiError(Error::NotFound(format!("没有这个接口: {}", uri.path()))))
}

pub async fn health(State(s): State<Arc<Service>>) -> Api<Value> {
    let accounts = s.list_accounts().map(|v| v.len()).unwrap_or(0);
    ok(json!({
        "ok": true,
        "version": env!("CARGO_PKG_VERSION"),
        "accounts": accounts,
        "port": s.runtime().map(|r| r.port),
    }))
}

// ---------- 账号 ----------

pub async fn list_accounts(State(s): State<Arc<Service>>) -> Api<Vec<AccountView>> {
    ok(s.list_accounts()?)
}

pub async fn save_account(State(s): State<Arc<Service>>, Json(input): Json<AccountInput>) -> Api<Account> {
    ok(s.save_account(&input)?)
}

pub async fn delete_account(State(s): State<Arc<Service>>, Path(id): Path<String>) -> Api<Value> {
    s.delete_account(&id)?;
    ok(json!({ "ok": true }))
}

pub async fn set_default_account(State(s): State<Arc<Service>>, Json(b): Json<Body>) -> Api<Value> {
    let id = b.account_id.filter(|id| !id.is_empty()).ok_or_else(|| Error::config("缺少 account_id"))?;
    s.set_default_account(&id)?;
    ok(json!({ "ok": true }))
}

/// 按邮箱批量打标签（AI 分类用）
#[derive(Deserialize)]
pub struct TagItem {
    pub email: String,
    /// 空串表示清除标签
    #[serde(default)]
    pub tag: String,
}

#[derive(Deserialize)]
pub struct TagBody {
    #[serde(default)]
    pub items: Vec<TagItem>,
}

pub async fn contacts_tag(State(s): State<Arc<Service>>, Json(b): Json<TagBody>) -> Api<Value> {
    let items: Vec<(String, String)> = b.items.into_iter().map(|i| (i.email, i.tag)).collect();
    ok(s.tag_contacts(&items)?)
}

// ---------- 邮件组 ----------

pub async fn groups_list(State(s): State<Arc<Service>>) -> Api<Vec<MailGroup>> {
    ok(s.list_groups()?)
}

pub async fn group_save(State(s): State<Arc<Service>>, Json(input): Json<MailGroupInput>) -> Api<MailGroup> {
    ok(s.save_group(&input)?)
}

pub async fn group_delete(State(s): State<Arc<Service>>, Path(id): Path<String>) -> Api<Value> {
    s.delete_group(&id)?;
    ok(json!({ "ok": true }))
}

pub async fn test_account(State(s): State<Arc<Service>>, Json(input): Json<AccountInput>) -> Api<AccountTestResult> {
    ok(s.test_account(&input).await?)
}

pub async fn presets(State(s): State<Arc<Service>>) -> Api<Vec<crate::providers::Preset>> {
    ok(s.presets())
}

// ---------- 文件夹与邮件 ----------

pub async fn folders(State(s): State<Arc<Service>>, uri: Uri) -> Api<Vec<Folder>> {
    let q = query(&uri);
    ok(s.list_folders(required(&q, "account_id")?)?)
}

pub async fn messages_query(State(s): State<Arc<Service>>, Json(f): Json<MsgFilter>) -> Api<MessagePage> {
    ok(s.list_messages(&f)?)
}

pub async fn messages_get(State(s): State<Arc<Service>>, uri: Uri) -> Api<MessagePage> {
    let q = query(&uri);
    let f = MsgFilter {
        account_id: q.get("account_id").cloned(),
        folder_id: num(&q, "folder_id"),
        local_folder_id: num(&q, "local_folder_id"),
        role: q.get("role").map(|r| FolderRole::parse(r)),
        query: q.get("q").cloned(),
        unread_only: flag(&q, "unread"),
        starred_only: flag(&q, "starred"),
        attachments_only: flag(&q, "attachments"),
        limit: num(&q, "limit"),
        offset: num(&q, "offset"),
    };
    ok(s.list_messages(&f)?)
}

pub async fn message(State(s): State<Arc<Service>>, Path(id): Path<i64>) -> Api<MessageDetail> {
    ok(s.get_message(id).await?)
}

/// 批量操作统一响应：保留单条 warning 兼容旧界面/MCP，同时给出完整提示列表和实际处理数
fn batch_response(result: BatchResult) -> Value {
    let warning = result.warning();
    json!({
        "ok": true,
        "warning": warning,
        "warnings": result.warnings,
        "affected": result.affected,
    })
}

pub async fn flags(State(s): State<Arc<Service>>, Json(b): Json<Body>) -> Api<Value> {
    let result = s.set_flags(&b.ids, b.unread, b.starred).await?;
    ok(batch_response(result))
}

pub async fn delete_messages(State(s): State<Arc<Service>>, Json(b): Json<Body>) -> Api<Value> {
    let result = s.delete_messages(&b.ids, b.permanent).await?;
    ok(batch_response(result))
}

pub async fn move_messages(State(s): State<Arc<Service>>, Json(b): Json<Body>) -> Api<Value> {
    let to = b.to.or(b.to_folder_id).ok_or_else(|| Error::config("缺少目标文件夹 to"))?;
    let result = s.move_messages(&b.ids, to).await?;
    ok(batch_response(result))
}

pub async fn fetch_full(State(s): State<Arc<Service>>, Json(b): Json<Body>) -> Api<Value> {
    let id = b.id.ok_or_else(|| Error::config("缺少 id"))?;
    s.fetch_full(id).await?;
    ok(json!({ "ok": true }))
}

// ---------- 本地虚拟文件夹与收信规则 ----------

pub async fn local_folders_list(State(s): State<Arc<Service>>) -> Api<Vec<LocalFolder>> {
    ok(s.list_local_folders()?)
}

pub async fn local_folder_save(
    State(s): State<Arc<Service>>,
    Json(input): Json<LocalFolderInput>,
) -> Api<LocalFolder> {
    ok(s.save_local_folder(&input)?)
}

pub async fn local_folder_delete(State(s): State<Arc<Service>>, Path(id): Path<i64>) -> Api<Value> {
    s.delete_local_folder(id)?;
    ok(json!({ "ok": true }))
}

pub async fn rules_list(State(s): State<Arc<Service>>) -> Api<Vec<LocalRule>> {
    ok(s.list_rules()?)
}

pub async fn rule_save(
    State(s): State<Arc<Service>>,
    Json(input): Json<LocalRuleInput>,
) -> Api<LocalRule> {
    ok(s.save_rule(&input)?)
}

pub async fn rule_delete(State(s): State<Arc<Service>>, Path(id): Path<i64>) -> Api<Value> {
    s.delete_rule(id)?;
    ok(json!({ "ok": true }))
}

pub async fn rules_apply(State(s): State<Arc<Service>>, Json(b): Json<Body>) -> Api<RuleApplyReport> {
    ok(s.apply_rules(b.rule_id, b.preview)?)
}

pub async fn messages_local_folders(
    State(s): State<Arc<Service>>,
    Json(b): Json<Body>,
) -> Api<Value> {
    let folder_id = b.folder_id.ok_or_else(|| Error::config("缺少 folder_id"))?;
    let affected = s.set_local_folders(&b.ids, folder_id, b.add)?;
    ok(json!({ "ok": true, "affected": affected }))
}

// ---------- 发送与草稿 ----------

pub async fn send(State(s): State<Arc<Service>>, Json(req): Json<SendRequest>) -> Api<SendResult> {
    ok(s.send(req).await?)
}

pub async fn drafts(State(s): State<Arc<Service>>, uri: Uri) -> Api<Vec<Draft>> {
    let q = query(&uri);
    ok(s.list_drafts(q.get("account_id").map(|s| s.as_str()))?)
}

pub async fn save_draft(State(s): State<Arc<Service>>, Json(d): Json<Draft>) -> Api<Draft> {
    ok(s.save_draft(d)?)
}

pub async fn delete_draft(State(s): State<Arc<Service>>, Path(id): Path<i64>) -> Api<Value> {
    s.delete_draft(id)?;
    ok(json!({ "ok": true }))
}

// ---------- 附件 ----------

pub async fn download_attachment(State(s): State<Arc<Service>>, Path(id): Path<i64>) -> Result<Response, ApiError> {
    let (data, filename, content_type) = s.attachment_data(id)?;
    let content_type = if content_type.is_empty() {
        "application/octet-stream".to_string()
    } else {
        content_type
    };
    let disposition = format!(
        "attachment; filename=\"{}\"; filename*=UTF-8''{}",
        filename.replace('"', "_"),
        encoded_filename(&filename)
    );
    let headers = [
        (header::CONTENT_TYPE, content_type),
        (header::CONTENT_DISPOSITION, disposition),
        (header::CONTENT_LENGTH, data.len().to_string()),
    ];
    Ok((StatusCode::OK, headers, data).into_response())
}

pub async fn save_attachment(State(s): State<Arc<Service>>, Path(id): Path<i64>, Json(b): Json<Body>) -> Api<Value> {
    let target = b.path.as_deref().map(PathBuf::from);
    let path = s.save_attachment(id, target.as_deref())?;
    ok(json!({ "path": path }))
}

// ---------- 通讯录 ----------

pub async fn contacts(State(s): State<Arc<Service>>, uri: Uri) -> Api<Vec<Contact>> {
    let q = query(&uri);
    ok(s.list_contacts(q.get("search").map(|s| s.as_str()), q.get("source").map(|s| s.as_str()))?)
}

/// 联系人数（含自动收集）与其中自动收集的数
pub async fn contact_counts(State(s): State<Arc<Service>>) -> Api<Value> {
    let (manual, auto) = s.contact_counts()?;
    ok(json!({ "total": manual + auto, "auto": auto }))
}

pub async fn save_contact(State(s): State<Arc<Service>>, Json(input): Json<ContactInput>) -> Api<Contact> {
    ok(s.save_contact(&input)?)
}

pub async fn delete_contact(State(s): State<Arc<Service>>, Path(id): Path<i64>) -> Api<Value> {
    s.delete_contact(id)?;
    ok(json!({ "ok": true }))
}

pub async fn promote_contact(State(s): State<Arc<Service>>, Json(b): Json<Body>) -> Api<Value> {
    let id = b.id.ok_or_else(|| Error::config("缺少 id"))?;
    s.promote_contact(id)?;
    ok(json!({ "ok": true }))
}

/// 停用/启用联系人：停用后写信联想不再带出
pub async fn contact_set_enabled(State(s): State<Arc<Service>>, Json(b): Json<Body>) -> Api<Value> {
    let id = b.id.ok_or_else(|| Error::config("缺少 id"))?;
    let enabled = b.enabled.ok_or_else(|| Error::config("缺少 enabled"))?;
    s.set_contact_enabled(id, enabled)?;
    ok(json!({ "ok": true }))
}

pub async fn suggest(State(s): State<Arc<Service>>, uri: Uri) -> Api<Vec<Contact>> {
    let q = query(&uri);
    let text = q.get("q").map(|s| s.as_str()).unwrap_or("");
    let limit = num(&q, "limit").unwrap_or(10);
    ok(s.suggest_contacts(text, limit)?)
}

/// 两种用法：请求体是联系人数组 → 直接导入；是 `{"path": "..."}` → 从外部通讯录文件导入
pub async fn contacts_import(State(s): State<Arc<Service>>, Json(v): Json<Value>) -> Api<Value> {
    if let Some(list) = v.as_array() {
        let items: Vec<ContactInput> = serde_json::from_value(Value::Array(list.clone()))
            .map_err(|e| Error::general(format!("联系人格式不对: {e}")))?;
        let imported = s.import_contacts(items, "import")?;
        return ok(json!({ "imported": imported }));
    }
    let path = v.get("path").and_then(|p| p.as_str());
    let report = s.import_contacts_file(path)?;
    ok(serde_json::to_value(report).map_err(Error::from)?)
}

pub async fn contacts_export(State(s): State<Arc<Service>>, Json(b): Json<Body>) -> Api<Value> {
    let report = s.export_contacts(b.path.as_deref(), b.include_auto)?;
    ok(serde_json::to_value(report).map_err(Error::from)?)
}

// ---------- 统计、设置、同步 ----------

pub async fn stats(State(s): State<Arc<Service>>, uri: Uri) -> Api<StatsReport> {
    let q = query(&uri);
    let days = num(&q, "days").unwrap_or(30);
    ok(s.stats(days, q.get("account_id").map(|s| s.as_str()))?)
}

pub async fn get_settings(State(s): State<Arc<Service>>) -> Api<AppSettings> {
    ok(s.get_settings()?)
}

pub async fn save_settings(State(s): State<Arc<Service>>, Json(st): Json<AppSettings>) -> Api<AppSettings> {
    ok(s.save_settings(st)?)
}

pub async fn patch_settings(
    State(s): State<Arc<Service>>,
    Json(patch): Json<crate::db::SettingsPatch>,
) -> Api<AppSettings> {
    ok(s.patch_settings(patch)?)
}

pub async fn sync(State(s): State<Arc<Service>>, Json(b): Json<Body>) -> Api<Vec<SyncReport>> {
    ok(s.sync_now(b.account_id.as_deref()).await)
}

pub async fn status(State(s): State<Arc<Service>>) -> Api<Value> {
    let list: Vec<Value> = s
        .statuses()
        .into_iter()
        .map(|(account_id, status)| json!({ "account_id": account_id, "status": status }))
        .collect();
    ok(json!(list))
}

pub async fn mcp_setup(State(s): State<Arc<Service>>) -> Api<Value> {
    ok(s.mcp_setup("mailhub-mcp", vec![])?)
}

// ---------- 存储位置、备份恢复 ----------

pub async fn storage_info(State(s): State<Arc<Service>>) -> Api<Value> {
    ok(s.storage_info())
}

/// 设置新的存储目录。成功后要重启程序：重启时按迁移标记搬数据
pub async fn set_storage_dir(State(s): State<Arc<Service>>, Json(b): Json<Body>) -> Api<Value> {
    let path = b
        .path
        .as_deref()
        .filter(|p| !p.trim().is_empty())
        .ok_or_else(|| Error::config("缺少存储目录"))?;
    s.set_storage_dir(path, b.migrate.unwrap_or(true))?;
    ok(json!({ "ok": true, "restart": true }))
}

pub async fn export_backup(State(s): State<Arc<Service>>, Json(b): Json<Body>) -> Api<BackupContents> {
    let (password, path) = backup_args(&b)?;
    ok(s.export_backup_to_file(password, path)?)
}

pub async fn import_backup(State(s): State<Arc<Service>>, Json(b): Json<Body>) -> Api<RestoreReport> {
    let (password, path) = backup_args(&b)?;
    ok(s.import_backup_from_file(path, password)?)
}

fn backup_args(b: &Body) -> Result<(&str, &str), Error> {
    let password = b.password.as_deref().filter(|p| !p.is_empty()).ok_or_else(|| Error::config("请填写备份密码"))?;
    let path = b.path.as_deref().filter(|p| !p.trim().is_empty()).ok_or_else(|| Error::config("缺少文件路径"))?;
    Ok((password, path))
}

// ---------- 在线备份 ----------
// 这些都要走网络，放到阻塞线程池里跑，别占住异步线程

pub async fn online_status(State(s): State<Arc<Service>>, uri: Uri) -> Api<Value> {
    let q = query(&uri);
    let ping = flag(&q, "ping");
    if ping {
        ok(blocking(move || s.online_status(true)).await?)
    } else {
        ok(s.online_status(false)?)
    }
}

pub async fn online_register(State(s): State<Arc<Service>>, Json(b): Json<Body>) -> Api<Value> {
    let username = required_field(&b.username, "用户名")?.to_string();
    let password = required_field(&b.password, "密码")?.to_string();
    let invite = b.invite.clone();
    ok(blocking(move || s.online_register(&username, &password, invite.as_deref())).await?)
}

pub async fn online_login(State(s): State<Arc<Service>>, Json(b): Json<Body>) -> Api<Value> {
    let username = required_field(&b.username, "用户名")?.to_string();
    let password = required_field(&b.password, "密码")?.to_string();
    ok(blocking(move || s.online_login(&username, &password)).await?)
}

pub async fn online_logout(State(s): State<Arc<Service>>) -> Api<Value> {
    ok(blocking(move || s.online_logout()).await?)
}

pub async fn online_upload(State(s): State<Arc<Service>>) -> Api<Value> {
    ok(blocking(move || s.online_upload()).await?)
}

pub async fn online_restore(State(s): State<Arc<Service>>, Json(b): Json<Body>) -> Api<RestoreReport> {
    let password = b.password.clone();
    ok(blocking(move || s.online_restore(password.as_deref())).await?)
}

pub async fn online_change_password(State(s): State<Arc<Service>>, Json(b): Json<Body>) -> Api<Value> {
    let new_password = required_field(&b.new_password, "新备份密码")?.to_string();
    ok(blocking(move || s.online_change_password(&new_password)).await?)
}

pub async fn online_unlink(State(s): State<Arc<Service>>, Json(b): Json<Body>) -> Api<Value> {
    ok(blocking(move || s.online_unlink(b.delete_cloud, b.password.as_deref())).await?)
}

fn required_field<'a>(v: &'a Option<String>, name: &str) -> Result<&'a str, Error> {
    v.as_deref().map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| Error::config(format!("请填写{name}")))
}
