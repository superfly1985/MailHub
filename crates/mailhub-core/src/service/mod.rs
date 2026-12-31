//! 服务层：桌面端（Tauri）、本地 HTTP、MCP 共用的统一入口。
//!
//! 数据库操作直接做（SQLite 很快）；发信放到阻塞线程池；IMAP 操作交给
//! 同步线程（它独占连接），界面和 MCP 都不自己连 IMAP。

mod backup;
mod contacts;
mod groups;
mod local;
mod mail;
mod online;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::{broadcast, oneshot};

use crate::config::AppPaths;
use crate::db::{self, Store};
use crate::error::{Error, ErrorKind, Result};
use crate::mail::{imap, smtp};
use crate::model::*;
use crate::providers;
use crate::secret::{key_for, AccountSecret, SecretStore};
use crate::sync::{Cmd, Ctx, SyncManager};

pub use backup::{BackupContents, RestoreReport};
pub use contacts::ContactSyncReport;
pub use online::{OnlineState, OnlineWorker};
pub use mail::MessagePage;

/// 批量操作结果：实际处理的邮件数，以及按分组收集到的提示。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BatchResult {
    pub affected: usize,
    pub warnings: Vec<String>,
}

impl BatchResult {
    /// 给旧调用方/界面用的单条提示：多条用全角分号连起来，没有提示时是 None
    pub fn warning(&self) -> Option<String> {
        if self.warnings.is_empty() {
            None
        } else {
            Some(self.warnings.join("；"))
        }
    }
}

/// 一个 (账号, 文件夹) 分组里要批量操作的邮件
struct BatchGroup {
    account: Account,
    folder: Folder,
    items: Vec<(i64, Option<u32>)>,
}

/// 批量操作先去重，保持首次出现的顺序
fn dedup_ids(ids: &[i64]) -> Vec<i64> {
    let mut seen = HashSet::with_capacity(ids.len());
    ids.iter().copied().filter(|id| seen.insert(*id)).collect()
}

/// 等 IMAP 操作返回的最长时间
const OP_TIMEOUT: Duration = Duration::from_secs(60);
/// 手动同步的最长时间（首次同步可能要拉很多邮件头）
const SYNC_TIMEOUT: Duration = Duration::from_secs(240);

/// 本地 HTTP 服务的连接信息（端口 + 令牌），MCP 进程靠它找到主程序
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeInfo {
    pub port: u16,
    pub token: String,
    pub pid: u32,
    pub version: String,
}

#[derive(Clone)]
pub struct Service {
    ctx: Arc<Ctx>,
    sync: Arc<SyncManager>,
    online: Arc<OnlineWorker>,
    runtime: Arc<std::sync::Mutex<Option<RuntimeInfo>>>,
}

fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..12].to_string()
}

fn local_part(email: &str) -> String {
    email.split('@').next().unwrap_or("").to_string()
}

/// 网易的 IMAP 是节点池，部分节点回 `*.yeah.net` 证书，默认放宽主机名校验
fn default_tls_mode(preset: &providers::Preset) -> TlsMode {
    match preset.id {
        "163" | "126" | "yeah" => TlsMode::Compat,
        _ => TlsMode::Strict,
    }
}

/// 文件名去掉路径分隔符和控制字符，截到安全长度
pub fn safe_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.').to_string();
    if trimmed.is_empty() {
        return "attachment".into();
    }
    trimmed.chars().take(120).collect()
}

/// 联网的阻塞操作放到线程池里跑
pub(crate) async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| Error::general(format!("后台任务异常结束: {e}")))?
}

/// 测试连接失败时，给用户一句能照着做的话
fn error_hint(e: &Error, preset_hint: &str) -> String {
    match e.kind() {
        ErrorKind::Cert => {
            "证书校验失败。网易邮箱请把「证书校验」设为「兼容」；公司自签证书的服务器可设为「不校验」".into()
        }
        ErrorKind::Auth => format!("检查授权码是否正确、网页版是否已开启 IMAP/SMTP 服务。{preset_hint}"),
        ErrorKind::RateLimited => "登录太频繁（网易限制登录次数），等 15 分钟左右再试".into(),
        ErrorKind::Network => {
            "检查网络、服务器地址和端口；公司网络可能封锁了 993 / 465 端口".into()
        }
        _ => String::new(),
    }
}

impl Service {
    pub fn open(paths: Arc<AppPaths>) -> Result<Self> {
        let secrets = crate::secret::new_store(&paths);
        Self::open_with_secrets(paths, secrets)
    }

    /// 用指定的凭据存储打开（测试时用内存实现，不碰系统凭据库）
    pub fn open_with_secrets(paths: Arc<AppPaths>, secrets: Arc<dyn SecretStore>) -> Result<Self> {
        let store = Arc::new(Store::open(&paths.db)?);
        let (events, _) = broadcast::channel(512);
        let ctx = Arc::new(Ctx {
            store,
            secrets,
            paths,
            events,
            online_dirty: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        });
        let sync = Arc::new(SyncManager::new(ctx.clone()));
        let online = OnlineWorker::spawn(ctx.clone(), Arc::clone(&sync));
        Ok(Self {
            ctx,
            sync,
            online,
            runtime: Arc::default(),
        })
    }

    pub fn ctx(&self) -> &Arc<Ctx> {
        &self.ctx
    }

    pub fn sync_manager(&self) -> &Arc<SyncManager> {
        &self.sync
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.ctx.events.subscribe()
    }

    pub fn start_sync(&self) -> Result<()> {
        self.sync.start_all()
    }

    pub fn shutdown(&self) {
        self.online.stop();
        self.sync.stop_all();
    }

    pub fn set_runtime(&self, info: RuntimeInfo) {
        *self.runtime.lock().unwrap() = Some(info);
    }

    pub fn runtime(&self) -> Option<RuntimeInfo> {
        self.runtime.lock().unwrap().clone()
    }

    /// 给 MCP 客户端看的接入配置
    pub fn mcp_setup(&self, command: &str, args: Vec<String>) -> Result<Value> {
        let info = self
            .runtime()
            .ok_or_else(|| Error::general("本地服务还没启动"))?;
        Ok(json!({
            "mcpServers": { "mailhub": { "command": command, "args": args } },
            "port": info.port,
        }))
    }

    /// 账号（指定或默认账号）
    pub(crate) fn account_or_default(&self, account_id: Option<&str>) -> Result<Account> {
        match account_id.filter(|s| !s.is_empty() && *s != "all") {
            Some(id) => self.ctx.store.get_account(id),
            None => self
                .ctx
                .store
                .default_account()?
                .ok_or_else(|| Error::config("还没有添加邮箱账号")),
        }
    }

    pub(crate) fn load_secret(&self, id: &str) -> Result<Option<AccountSecret>> {
        let Some(raw) = self.ctx.secrets.get(&key_for(id))? else {
            return Ok(None);
        };
        Ok(serde_json::from_str(&raw).ok())
    }

    fn has_secret(&self, id: &str) -> bool {
        matches!(self.ctx.secrets.get(&key_for(id)), Ok(Some(_)))
    }

    // ---------- 账号 ----------

    pub fn presets(&self) -> Vec<providers::Preset> {
        providers::all()
    }

    pub fn list_accounts(&self) -> Result<Vec<AccountView>> {
        let unread: HashMap<String, i64> = self
            .ctx
            .store
            .unread_by_account()?
            .into_iter()
            .collect();
        Ok(self
            .ctx
            .store
            .list_accounts()?
            .into_iter()
            .map(|account| {
                let status = self.sync.status(&account.id);
                let has_password = self.has_secret(&account.id);
                let unread = unread.get(&account.id).copied().unwrap_or(0);
                AccountView {
                    account,
                    status,
                    unread,
                    has_password,
                }
            })
            .collect())
    }

    /// 把表单内容变成账号配置（不落库，不碰授权码）
    fn compose_account(&self, input: &AccountInput) -> Result<Account> {
        let email = input.email.trim().to_ascii_lowercase();
        let local = local_part(&email);
        if !email.contains('@') || local.is_empty() {
            return Err(Error::config("邮箱地址不完整"));
        }
        let preset = if input.provider.is_empty() {
            providers::detect(&email).unwrap_or(&providers::CUSTOM)
        } else {
            providers::find(&input.provider).unwrap_or(&providers::CUSTOM)
        };
        let existing = input
            .id
            .as_deref()
            .filter(|id| !id.is_empty())
            .and_then(|id| self.ctx.store.get_account(id).ok());
        let custom = preset.id == "custom";
        let provider_changed = existing.as_ref().map_or(true, |a| a.provider != preset.id);
        let server = |host: &str, port: u16| ServerConf {
            host: host.to_string(),
            port,
            security: Security::Ssl,
            username: String::new(),
        };
        let mut account = existing.unwrap_or_else(|| {
            let sort = self
                .ctx
                .store
                .list_accounts()
                .map(|v| v.len() as i32)
                .unwrap_or(0);
            Account {
                id: new_id(),
                email: email.clone(),
                display_name: local.clone(),
                label: local.chars().take(12).collect(),
                provider: preset.id.to_string(),
                imap: server(preset.imap_host, preset.imap_port),
                smtp: server(preset.smtp_host, preset.smtp_port),
                tls_mode: default_tls_mode(preset),
                is_default: sort == 0,
                enabled: true,
                poll_interval_secs: 60,
                idle_enabled: true,
                initial_sync_days: 90,
                sort,
                created_at: db::now(),
            }
        });

        account.email = email.clone();
        if !input.display_name.trim().is_empty() {
            account.display_name = input.display_name.trim().to_string();
        }
        if !input.label.trim().is_empty() {
            account.label = input.label.trim().to_string();
        }
        account.provider = preset.id.to_string();
        if let Some(s) = input.imap.clone() {
            account.imap = s;
        } else if provider_changed && !custom {
            account.imap = server(preset.imap_host, preset.imap_port);
        }
        if let Some(s) = input.smtp.clone() {
            account.smtp = s;
        } else if provider_changed && !custom {
            account.smtp = server(preset.smtp_host, preset.smtp_port);
        }
        account.tls_mode = input.tls_mode.unwrap_or(if provider_changed {
            default_tls_mode(preset)
        } else {
            account.tls_mode
        });
        if let Some(v) = input.enabled {
            account.enabled = v;
        }
        if let Some(v) = input.is_default {
            account.is_default = v;
        }
        if let Some(v) = input.poll_interval_secs {
            account.poll_interval_secs = v.clamp(15, 3600);
        }
        if let Some(v) = input.idle_enabled {
            account.idle_enabled = v;
        }
        if let Some(v) = input.initial_sync_days {
            account.initial_sync_days = v.clamp(1, 3650);
        }
        if account.imap.host.trim().is_empty() {
            return Err(Error::config("请填写 IMAP 服务器地址"));
        }
        if account.smtp.host.trim().is_empty() {
            return Err(Error::config("请填写 SMTP 服务器地址"));
        }
        if account.imap.port == 0 || account.smtp.port == 0 {
            return Err(Error::config("服务器端口不对"));
        }
        Ok(account)
    }

    /// 新增或修改账号。授权码只进系统凭据库，任何日志都不记。
    pub fn save_account(&self, input: &AccountInput) -> Result<Account> {
        let account = self.compose_account(input)?;
        let mut secret: AccountSecret = self.load_secret(&account.id)?.unwrap_or_default();
        if let Some(code) = input
            .auth_code
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
        {
            secret.password = code.to_string();
        }
        if let Some(code) = input
            .smtp_auth_code
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
        {
            secret.smtp_password = Some(code.to_string());
        }
        if secret.password.is_empty() {
            return Err(Error::config("请填写邮箱授权码（不是登录密码）"));
        }
        let is_new = self.ctx.store.get_account(&account.id).is_err();
        if is_new {
            self.ctx.store.insert_account(&account)?;
        } else {
            self.ctx.store.update_account(&account)?;
        }
        if let Err(e) = self
            .ctx
            .secrets
            .set(&key_for(&account.id), &serde_json::to_string(&secret)?)
        {
            if is_new {
                let _ = self.ctx.store.delete_account(&account.id);
            }
            return Err(e);
        }
        if account.is_default {
            self.ctx.store.set_default_account(&account.id)?;
        } else {
            self.ensure_default()?;
        }
        if account.enabled {
            self.sync.reload(&account.id);
        } else {
            self.sync.stop(&account.id);
        }
        self.mark_online_dirty();
        Ok(account)
    }

    /// 保证有且只有一个默认发件账号
    fn ensure_default(&self) -> Result<()> {
        let accounts = self.ctx.store.list_accounts()?;
        let defaults: Vec<&Account> = accounts.iter().filter(|a| a.is_default).collect();
        match defaults.first() {
            Some(_) if defaults.len() == 1 => Ok(()),
            Some(one) => self.ctx.store.set_default_account(&one.id),
            None => match accounts.iter().find(|a| a.enabled).or_else(|| accounts.first()) {
                Some(a) => self.ctx.store.set_default_account(&a.id),
                None => Ok(()),
            },
        }
    }

    pub fn set_default_account(&self, id: &str) -> Result<()> {
        self.ctx.store.get_account(id)?;
        self.ctx.store.set_default_account(id)?;
        self.mark_online_dirty();
        Ok(())
    }

    pub fn delete_account(&self, id: &str) -> Result<()> {
        self.sync.stop(id);
        let _ = self.ctx.secrets.delete(&key_for(id));
        self.ctx.store.delete_account(id)?;
        let _ = std::fs::remove_dir_all(self.ctx.paths.mail_dir.join(id));
        self.mark_online_dirty();
        self.ensure_default()
    }

    // ---------- 存储位置 ----------

    /// 当前数据目录在哪里、占了多少空间、能不能改（环境变量指定的改不了）
    pub fn storage_info(&self) -> Value {
        json!({
            "data_dir": crate::config::display_path(&self.ctx.paths.root),
            "default_dir": crate::config::display_path(&crate::config::default_root().unwrap_or_default()),
            "size_bytes": crate::config::dir_size(&self.ctx.paths.root),
            "changeable": std::env::var_os("MAILHUB_DATA_DIR").is_none(),
        })
    }

    /// 用户在设置里选了新的存储目录：校验后写指针文件，重启时完成迁移。
    /// `migrate` 是二次确认的结果——要不要把历史数据搬过去。
    pub fn set_storage_dir(&self, path: &str, migrate: bool) -> Result<()> {
        if std::env::var_os("MAILHUB_DATA_DIR").is_some() {
            return Err(Error::config("存储目录当前由环境变量 MAILHUB_DATA_DIR 指定，改不了"));
        }
        let default = crate::config::default_root()?;
        let candidate = PathBuf::from(path.trim().trim_matches('"'));
        validate_storage_dir(&candidate, &self.ctx.paths.root, &default)?;
        std::fs::create_dir_all(&candidate)
            .map_err(|e| Error::config(format!("目录创建失败 {}: {e}", candidate.display())))?;
        let probe = candidate.join(".mailhub-write-test");
        std::fs::write(&probe, b"ok")
            .map_err(|e| Error::config(format!("目录不可写 {}: {e}", candidate.display())))?;
        let _ = std::fs::remove_file(&probe);
        crate::config::write_data_location(
            &default,
            &crate::config::DataLocation { dir: candidate.to_string_lossy().into_owned(), migrate },
        )
    }

    /// 设置页"测试连接"：IMAP 和 SMTP 各试各的，各报各的结果。
    /// 也允许只传已保存账号的 id（MCP 添加账号后就是这么调的），其余配置从库里补全。
    pub async fn test_account(&self, input: &AccountInput) -> Result<AccountTestResult> {
        let resolved;
        let input = if input.email.trim().is_empty() {
            let id = input
                .id
                .as_deref()
                .filter(|id| !id.is_empty())
                .ok_or_else(|| Error::config("邮箱地址不完整"))?;
            let saved = self.ctx.store.get_account(id)?;
            resolved = AccountInput {
                id: Some(saved.id),
                email: saved.email,
                display_name: saved.display_name,
                label: saved.label,
                provider: saved.provider,
                imap: Some(saved.imap),
                smtp: Some(saved.smtp),
                tls_mode: Some(saved.tls_mode),
                ..Default::default()
            };
            &resolved
        } else {
            input
        };
        let account = self.compose_account(input)?;
        let password = match input
            .auth_code
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
        {
            Some(code) => code.to_string(),
            None => self
                .load_secret(&account.id)?
                .map(|s| s.password)
                .unwrap_or_default(),
        };
        if password.is_empty() {
            return Err(Error::config("请先填写授权码再测试"));
        }
        let smtp_password = input
            .smtp_auth_code
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .map(|c| c.to_string())
            .unwrap_or_else(|| password.clone());

        let a = account.clone();
        let p = password.clone();
        let imap_result = blocking(move || {
            let mut conn = imap::connect(&a, &p)?;
            let folders = conn.list_folders()?;
            conn.logout();
            Ok(folders.len())
        })
        .await;
        let a = account.clone();
        let smtp_result =
            blocking(move || smtp::test_connection(&a, &smtp_password)).await;

        let preset_hint = providers::find(&account.provider)
            .map(|p| p.hint)
            .unwrap_or("");
        let imap_err = imap_result.err();
        let hint = imap_err.as_ref().map(|e| error_hint(e, preset_hint));
        Ok(AccountTestResult {
            imap: imap_err.map(|e| e.to_string()),
            smtp: smtp_result.err().map(|e| e.to_string()),
            provider: account.provider.clone(),
            hint,
        })
    }

    // ---------- 文件夹与邮件 ----------

    pub fn list_folders(&self, account_id: &str) -> Result<Vec<Folder>> {
        self.ctx.store.list_folders(account_id)
    }

    pub fn list_messages(&self, f: &MsgFilter) -> Result<MessagePage> {
        let (messages, total) = self.ctx.store.list_messages(f)?;
        Ok(MessagePage { messages, total })
    }

    /// 取邮件详情；正文还没下载的先去取
    pub async fn get_message(&self, id: i64) -> Result<MessageDetail> {
        let d = self.ctx.store.get_detail(id)?;
        if d.summary.downloaded {
            return Ok(d);
        }
        // 取不到就把现有的（只有头信息）给出去，界面会提示"正文未下载"
        let _ = self.fetch_full(id).await;
        self.ctx.store.get_detail(id)
    }

    pub fn get_detail(&self, id: i64) -> Result<MessageDetail> {
        self.ctx.store.get_detail(id)
    }

    pub async fn fetch_full(&self, id: i64) -> Result<()> {
        let s = self.ctx.store.get_summary(id)?;
        self.sync
            .call(&s.account_id, Duration::from_secs(180), |reply| Cmd::FetchFull {
                message_id: id,
                reply,
            })
            .await
    }

    /// 标已读/未读、星标。先改本地，再把服务器那半边交给同步线程。
    /// 返回要给界面看的提示（比如"账号未连接，联网后自动同步"）。
    pub async fn set_flags(
        &self,
        ids: &[i64],
        unread: Option<bool>,
        starred: Option<bool>,
    ) -> Result<BatchResult> {
        let ids = dedup_ids(ids);
        if ids.is_empty() || (unread.is_none() && starred.is_none()) {
            return Ok(BatchResult::default());
        }
        let summaries = self.load_summaries(&ids)?;
        let mut groups = self.group_messages(&summaries)?;
        self.resolve_group_uids(&mut groups).await?;

        self.ctx.store.set_flags(&ids, unread, starred)?;
        let mut queries: Vec<String> = Vec::new();
        match unread {
            Some(false) => queries.push("+FLAGS (\\Seen)".into()),
            Some(true) => queries.push("-FLAGS (\\Seen)".into()),
            None => {}
        }
        match starred {
            Some(false) => queries.push("-FLAGS (\\Flagged)".into()),
            Some(true) => queries.push("+FLAGS (\\Flagged)".into()),
            None => {}
        }
        let mut result = BatchResult {
            affected: ids.len(),
            warnings: Vec::new(),
        };
        for group in groups {
            let BatchGroup { account, folder, items } = group;
            for q in &queries {
                let op = json!({"type": "flags", "query": q});
                let (pending, uids) = self.enqueue(&account.id, folder.id, &items, op)?;
                let query = q.clone();
                if let Some(w) = self
                    .server_op(&account.id, &folder.name, &uids, &pending, |pending_ids, folder, uids, reply| {
                        Cmd::Flag {
                            pending_ids,
                            folder,
                            uids,
                            query,
                            reply,
                        }
                    })
                    .await?
                {
                    result.warnings.push(w);
                }
            }
        }
        Ok(result)
    }

    /// 删除：非彻底删除 = 移到"已删除"；已经在已删除里、或服务器没有已删除文件夹，就彻底删
    pub async fn delete_messages(&self, ids: &[i64], permanent: bool) -> Result<BatchResult> {
        let ids = dedup_ids(ids);
        if ids.is_empty() {
            return Ok(BatchResult::default());
        }
        let summaries = self.load_summaries(&ids)?;
        let mut groups = self.group_messages(&summaries)?;
        // 先把各账号的已删除文件夹找好，失败时还没动任何邮件
        let mut trashes: HashMap<String, Option<Folder>> = HashMap::new();
        for group in &groups {
            if !trashes.contains_key(&group.account.id) {
                let trash = self
                    .ctx
                    .store
                    .folder_by_role(&group.account.id, FolderRole::Trash)?;
                trashes.insert(group.account.id.clone(), trash);
            }
        }
        self.resolve_group_uids(&mut groups).await?;

        let mut result = BatchResult::default();
        for group in groups {
            let BatchGroup { account, folder, items } = group;
            let trash = trashes.get(&account.id).cloned().flatten();
            let hard = permanent || folder.role == FolderRole::Trash || trash.is_none();
            if hard {
                let op = json!({"type": "delete"});
                let (pending, uids) = self.enqueue(&account.id, folder.id, &items, op)?;
                for (id, _) in &items {
                    self.remove_local(*id)?;
                }
                result.affected += items.len();
                if let Some(w) = self
                    .server_op(&account.id, &folder.name, &uids, &pending, |pending_ids, folder, uids, reply| {
                        Cmd::Delete {
                            pending_ids,
                            folder,
                            uids,
                            reply,
                        }
                    })
                    .await?
                {
                    result.warnings.push(w);
                }
            } else {
                let trash = trash.unwrap();
                let op = json!({"type": "move", "to": trash.name});
                let (pending, uids) = self.enqueue(&account.id, folder.id, &items, op)?;
                for (id, _) in &items {
                    self.ctx.store.detach_uid(*id)?;
                    self.ctx.store.move_local(*id, trash.id)?;
                }
                result.affected += items.len();
                let to = trash.name.clone();
                if let Some(w) = self
                    .server_op(&account.id, &folder.name, &uids, &pending, |pending_ids, folder, uids, reply| {
                        Cmd::Move {
                            pending_ids,
                            folder,
                            uids,
                            to,
                            reply,
                        }
                    })
                    .await?
                {
                    result.warnings.push(w);
                }
            }
        }
        Ok(result)
    }

    pub async fn move_messages(&self, ids: &[i64], to_folder_id: i64) -> Result<BatchResult> {
        let target = self.ctx.store.get_folder(to_folder_id)?;
        let ids = dedup_ids(ids);
        if ids.is_empty() {
            return Ok(BatchResult::default());
        }
        let summaries = self.load_summaries(&ids)?;
        // 跨账号整体校验必须在任何移动/同步之前做完，不能挪了一部分才报错
        if summaries.iter().any(|s| s.account_id != target.account_id) {
            return Err(Error::config("不能把邮件移到别的账号下"));
        }
        let mut groups = self.group_messages(&summaries)?;
        self.resolve_group_uids(&mut groups).await?;

        let mut result = BatchResult::default();
        for group in groups {
            let BatchGroup { account, folder, items } = group;
            if folder.id == target.id {
                continue;
            }
            let op = json!({"type": "move", "to": target.name});
            let (pending, uids) = self.enqueue(&account.id, folder.id, &items, op)?;
            for (id, _) in &items {
                self.ctx.store.detach_uid(*id)?;
                self.ctx.store.move_local(*id, target.id)?;
            }
            result.affected += items.len();
            let to = target.name.clone();
            if let Some(w) = self
                .server_op(&account.id, &folder.name, &uids, &pending, |pending_ids, folder, uids, reply| {
                    Cmd::Move {
                        pending_ids,
                        folder,
                        uids,
                        to,
                        reply,
                    }
                })
                .await?
            {
                result.warnings.push(w);
            }
        }
        Ok(result)
    }

    /// 按去重后的 ID 顺序把每封邮件都取出来；有一封不存在就整体失败，不改任何状态
    fn load_summaries(&self, ids: &[i64]) -> Result<Vec<MessageSummary>> {
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            out.push(self.ctx.store.get_summary(*id)?);
        }
        Ok(out)
    }

    /// 按 (账号, 文件夹) 归并，保持首次出现的顺序，提示和入队顺序才稳定
    fn group_messages(&self, summaries: &[MessageSummary]) -> Result<Vec<BatchGroup>> {
        let mut index: HashMap<(String, i64), usize> = HashMap::new();
        let mut grouped: Vec<(String, i64, Vec<(i64, Option<u32>)>)> = Vec::new();
        for s in summaries {
            let key = (s.account_id.clone(), s.folder_id);
            let idx = match index.get(&key) {
                Some(&idx) => idx,
                None => {
                    let idx = grouped.len();
                    index.insert(key.clone(), idx);
                    grouped.push((key.0, key.1, Vec::new()));
                    idx
                }
            };
            grouped[idx].2.push((s.id, s.uid));
        }
        let mut out = Vec::with_capacity(grouped.len());
        for (account_id, folder_id, items) in grouped {
            let account = self.ctx.store.get_account(&account_id)?;
            let folder = self.ctx.store.get_folder(folder_id)?;
            out.push(BatchGroup {
                account,
                folder,
                items,
            });
        }
        Ok(out)
    }

    /// 本地还没有服务器 uid 的（刚挪过文件夹、刚发完还没补传）先让同步线程把 uid 认回来，
    /// 不然操作只改了本地，服务器上那份下次同步又会出现。
    /// 必须在所有校验通过之后、真正改本地状态之前调用。
    async fn resolve_group_uids(&self, groups: &mut [BatchGroup]) -> Result<()> {
        for group in groups.iter_mut() {
            if group.items.iter().any(|(_, uid)| uid.is_none()) {
                let account_id = group.account.id.clone();
                let folder_id = group.folder.id;
                self.resync_folder(&account_id, folder_id).await;
                for (id, uid) in group.items.iter_mut() {
                    if uid.is_none() {
                        *uid = self.ctx.store.get_summary(*id)?.uid;
                    }
                }
            }
        }
        Ok(())
    }

    /// 让同步线程看一下这个文件夹有没有新进来的邮件（结果不抛错，拿不到就按没有处理）
    async fn resync_folder(&self, account_id: &str, folder_id: i64) {
        if !self.sync.running(account_id) {
            return;
        }
        let _ = self
            .sync
            .call(account_id, OP_TIMEOUT, |reply| Cmd::ResyncFolder {
                folder_id,
                reply,
            })
            .await;
    }

    /// 记进待回放队列，返回 (队列记录 id, 服务器 uid)。本地留档的邮件没有 uid，不用回放。
    fn enqueue(
        &self,
        account_id: &str,
        folder_id: i64,
        items: &[(i64, Option<u32>)],
        op: Value,
    ) -> Result<(Vec<i64>, Vec<u32>)> {
        let mut pending = Vec::new();
        let mut uids = Vec::new();
        for (_, uid) in items {
            if let Some(uid) = uid {
                pending.push(self.ctx.store.enqueue_op(account_id, folder_id, *uid, op.clone())?);
                uids.push(*uid);
            }
        }
        Ok((pending, uids))
    }

    /// 本地已经改好，把服务器那半边交给同步线程：命令发得出去就等结果，
    /// 发不出去（没连上）也不怕，重连后会按队列补做。返回要给界面看的提示。
    async fn server_op(
        &self,
        account_id: &str,
        folder_name: &str,
        uids: &[u32],
        pending: &[i64],
        make: impl FnOnce(Vec<i64>, String, Vec<u32>, oneshot::Sender<Result<()>>) -> Cmd,
    ) -> Result<Option<String>> {
        if uids.is_empty() {
            return Ok(None);
        }
        if !self.sync.running(account_id) {
            return Ok(Some("账号未连接：改动已保存，联网后自动同步到服务器".into()));
        }
        let (tx, rx) = oneshot::channel();
        let cmd = make(pending.to_vec(), folder_name.to_string(), uids.to_vec(), tx);
        if let Err(e) = self.sync.send(account_id, cmd) {
            return Ok(Some(e.to_string()));
        }
        let outcome = tokio::time::timeout(OP_TIMEOUT, rx).await;
        Ok(match outcome {
            Ok(Ok(Ok(()))) => None,
            Ok(Ok(Err(e))) => Some(e.to_string()),
            Ok(Err(_)) => Some("同步线程已退出：改动已保存，联网后自动同步".into()),
            Err(_) => Some("操作超时或连接中断：改动已保存，联网后自动同步".into()),
        })
    }

    fn remove_local(&self, id: i64) -> Result<()> {
        if let Ok(Some(p)) = self.ctx.store.eml_path_of(id) {
            let _ = std::fs::remove_file(p);
        }
        let _ = std::fs::remove_dir_all(self.ctx.paths.attachment_dir(id));
        self.ctx.store.delete_message(id)
    }

    /// 手动同步。返回每个账号的结果（失败的也带着原因返回，不抛错）。
    pub async fn sync_now(&self, account_id: Option<&str>) -> Vec<SyncReport> {
        let ids: Vec<String> = match account_id.filter(|s| !s.is_empty() && *s != "all") {
            Some(id) => vec![id.to_string()],
            None => self
                .ctx
                .store
                .list_accounts()
                .map(|v| v.into_iter().filter(|a| a.enabled).map(|a| a.id).collect())
                .unwrap_or_default(),
        };
        let mut out = Vec::new();
        for id in ids {
            if !self.sync.running(&id) {
                self.sync.start(&id);
            }
            let started = std::time::Instant::now();
            let r = self
                .sync
                .call(&id, SYNC_TIMEOUT, |reply| Cmd::Sync { reply })
                .await;
            out.push(r.unwrap_or_else(|e| SyncReport {
                account_id: id.clone(),
                ok: false,
                new_messages: 0,
                elapsed_ms: started.elapsed().as_millis() as u64,
                error: Some(e.to_string()),
            }));
        }
        out
    }

    pub fn statuses(&self) -> Vec<(String, AccountStatus)> {
        self.ctx
            .store
            .list_accounts()
            .map(|v| v.into_iter().map(|a| (a.id.clone(), self.sync.status(&a.id))).collect())
            .unwrap_or_default()
    }
}

/// 存储目录的纯校验：绝对路径、不是现在的目录、不和默认目录互相嵌套
fn validate_storage_dir(candidate: &Path, current: &Path, default: &Path) -> Result<()> {
    if !candidate.is_absolute() {
        return Err(Error::config("请填一个完整的绝对路径，例如 D:/MailData"));
    }
    if candidate == current {
        return Err(Error::config("这已经是当前存储目录"));
    }
    if candidate.starts_with(default) || default.starts_with(candidate) {
        return Err(Error::config("新目录不能和默认数据目录互相嵌套"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_dir_validation() {
        let tmp = tempfile::tempdir().unwrap();
        let current = tmp.path().join("current");
        let default = tmp.path().join("default");
        let ok = tmp.path().join("elsewhere");
        assert!(validate_storage_dir(&ok, &current, &default).is_ok());
        // 相对路径不合格：join 出来的路径看着像完整的，实际带不上盘符
        let relative = PathBuf::from("relative");
        assert!(validate_storage_dir(&relative, &current, &default).is_err());
        assert!(validate_storage_dir(&current, &current, &default).is_err());
        assert!(validate_storage_dir(&default, &current, &default).is_err());
        // 谁包含谁都不行
        assert!(validate_storage_dir(&default.join("sub"), &current, &default).is_err());
    }
}
