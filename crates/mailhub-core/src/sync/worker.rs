//! 每个账号一个同步线程。流程：连接 → 列目录 → 回放离线操作 → 同步各文件夹 →
//! 补齐正文 → 在收件箱上 IDLE（不支持就轮询）→ 有变化或到期时再同步。
//! 服务层的命令随时可以把 IDLE 叫醒。

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{Local, TimeZone};
use tokio::sync::oneshot;

use crate::db::{infer_role, FolderSyncState, NewAttachment, Store};
use crate::error::{Error, ErrorKind, Result};
use crate::mail::imap::{self, IdleOutcome, ImapConn, PartKind, PartInfo, RawFolder, RawHeaders, Selected};
use crate::mail::mime;
use crate::mail::wake::WakeFlag;
use crate::model::*;
use crate::secret::{AccountSecret, SecretStore};
use crate::text;

/// 超过这个大小的邮件不整封下载，只取正文部分
const FULL_LIMIT: u32 = 2 * 1024 * 1024;
/// 首次同步最多拉多少封的头
const MAX_INITIAL: usize = 5000;
/// 首次同步时顺带下载最近多少封的正文，其余趁空闲补
const INITIAL_BODIES: usize = 200;
/// 后台补正文每批多少封
const BACKFILL: i64 = 20;
/// 至少每隔这么久做一次完整的标记/删除核对
const FULL_CHECK_INTERVAL: Duration = Duration::from_secs(600);
/// 单次 IDLE 的上限（服务器一般 30 分钟掐断空闲连接）
const MAX_IDLE: Duration = Duration::from_secs(1500);

/// settings 表里记“有改动还没传上云端”的标记；启动时据此补传，退出前没传完也不丢
pub const ONLINE_DIRTY_KEY: &str = "online_dirty_pending";

/// 线程间共享的东西
#[derive(Clone)]
pub struct Ctx {
    pub store: Arc<Store>,
    pub secrets: Arc<dyn SecretStore>,
    pub paths: Arc<crate::config::AppPaths>,
    pub events: tokio::sync::broadcast::Sender<Event>,
    /// 同步线程自动学到的联系人/命中的规则也要让云端自动上传看到
    pub online_dirty: Arc<AtomicBool>,
}

impl Ctx {
    pub fn emit(&self, e: Event) {
        let _ = self.events.send(e);
    }

    pub fn mark_online_dirty(&self) {
        // 每次改动都换一个唯一标记写进库里：进程立刻退出也能在下次启动补传；
        // 上传成功后按这轮开始时的标记值条件清除，上传期间的新改动不会被误删
        let marker = uuid::Uuid::new_v4().simple().to_string();
        if let Err(e) = self.store.set_kv(ONLINE_DIRTY_KEY, &marker) {
            tracing::warn!(target: "mailhub_core::sync", error = %e, "记录云端待同步标记失败");
        }
        self.online_dirty.store(true, Ordering::SeqCst);
    }
}

/// 服务层 → 同步线程
pub enum Cmd {
    Stop,
    /// 账号配置变了，重连
    Reload,
    Sync {
        reply: oneshot::Sender<Result<SyncReport>>,
    },
    SyncFolder {
        folder_id: i64,
        reply: oneshot::Sender<Result<()>>,
    },
    /// 只看看有没有新进来的邮件，不下正文。用在"刚挪过来的邮件还没认到 uid"这种场合
    ResyncFolder {
        folder_id: i64,
        reply: oneshot::Sender<Result<()>>,
    },
    FetchFull {
        message_id: i64,
        reply: oneshot::Sender<Result<()>>,
    },
    Flag {
        pending_ids: Vec<i64>,
        folder: String,
        uids: Vec<u32>,
        /// `+FLAGS (\\Seen)` / `-FLAGS (\\Seen)` / `+FLAGS (\\Flagged)`
        query: String,
        reply: oneshot::Sender<Result<()>>,
    },
    Move {
        pending_ids: Vec<i64>,
        folder: String,
        uids: Vec<u32>,
        to: String,
        reply: oneshot::Sender<Result<()>>,
    },
    Delete {
        pending_ids: Vec<i64>,
        folder: String,
        uids: Vec<u32>,
        reply: oneshot::Sender<Result<()>>,
    },
    Append {
        folder: String,
        flags: Vec<String>,
        /// 秒级时间戳
        date: Option<i64>,
        raw: Vec<u8>,
        reply: oneshot::Sender<Result<()>>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flow {
    Continue,
    Stop,
    Reload,
}

#[derive(Clone)]
pub struct WorkerHandle {
    tx: Sender<Cmd>,
    status: Arc<Mutex<AccountStatus>>,
    /// 当前连接的唤醒开关（IDLE 时用）
    wake: Arc<Mutex<Option<WakeFlag>>>,
}

impl WorkerHandle {
    pub fn send(&self, cmd: Cmd) -> Result<()> {
        self.tx
            .send(cmd)
            .map_err(|_| Error::offline("同步线程已退出"))?;
        if let Some(w) = self.wake.lock().unwrap().as_ref() {
            w.set();
        }
        Ok(())
    }

    pub fn status(&self) -> AccountStatus {
        self.status.lock().unwrap().clone()
    }
}

/// 管理所有账号的同步线程
pub struct SyncManager {
    ctx: Arc<Ctx>,
    workers: Mutex<HashMap<String, WorkerHandle>>,
}

impl SyncManager {
    pub fn new(ctx: Arc<Ctx>) -> Self {
        Self {
            ctx,
            workers: Mutex::new(HashMap::new()),
        }
    }

    pub fn ctx(&self) -> &Arc<Ctx> {
        &self.ctx
    }

    pub fn running(&self, account_id: &str) -> bool {
        self.workers.lock().unwrap().contains_key(account_id)
    }

    /// 启动（已在跑就不重复启动）
    pub fn start(&self, account_id: &str) {
        let mut map = self.workers.lock().unwrap();
        if map.contains_key(account_id) {
            return;
        }
        let (tx, rx) = channel::<Cmd>();
        let status = Arc::new(Mutex::new(AccountStatus::default()));
        let wake = Arc::new(Mutex::new(None::<WakeFlag>));
        let handle = WorkerHandle {
            tx,
            status: status.clone(),
            wake: wake.clone(),
        };
        let ctx = self.ctx.clone();
        let id = account_id.to_string();
        let spawned = std::thread::Builder::new()
            .name(format!("sync-{id}"))
            .spawn(move || run(id, ctx, rx, status, wake));
        if spawned.is_ok() {
            map.insert(account_id.to_string(), handle);
        }
    }

    pub fn start_all(&self) -> Result<()> {
        for a in self.ctx.store.list_accounts()? {
            if a.enabled {
                self.start(&a.id);
            }
        }
        Ok(())
    }

    pub fn stop(&self, account_id: &str) {
        if let Some(h) = self.workers.lock().unwrap().remove(account_id) {
            let _ = h.send(Cmd::Stop);
        }
    }

    pub fn stop_all(&self) {
        let handles: Vec<WorkerHandle> =
            self.workers.lock().unwrap().drain().map(|(_, h)| h).collect();
        for h in handles {
            let _ = h.send(Cmd::Stop);
        }
    }

    /// 账号设置改了：重启线程让它用新配置重连
    pub fn reload(&self, account_id: &str) {
        self.stop(account_id);
        self.start(account_id);
    }

    pub fn handle(&self, account_id: &str) -> Result<WorkerHandle> {
        self.workers
            .lock()
            .unwrap()
            .get(account_id)
            .cloned()
            .ok_or_else(|| Error::offline("账号未连接"))
    }

    pub fn send(&self, account_id: &str, cmd: Cmd) -> Result<()> {
        self.handle(account_id)?.send(cmd)
    }

    /// 发命令并等结果
    pub async fn call<T: Send + 'static>(
        &self,
        account_id: &str,
        timeout: Duration,
        make: impl FnOnce(oneshot::Sender<Result<T>>) -> Cmd,
    ) -> Result<T> {
        let (tx, rx) = oneshot::channel();
        self.send(account_id, make(tx))?;
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(Ok(v))) => Ok(v),
            Ok(Ok(Err(e))) => Err(e),
            Ok(Err(_)) => Err(Error::offline("同步线程已退出")),
            Err(_) => Err(Error::offline("操作超时")),
        }
    }

    pub fn status(&self, account_id: &str) -> AccountStatus {
        self.workers
            .lock()
            .unwrap()
            .get(account_id)
            .map(|h| h.status())
            .unwrap_or_default()
    }
}

// ---------- 线程主体 ----------

/// 出错后的等待时间（秒）。授权码错误、证书错误不会自己好，等久一点；断网用指数退避。
fn retry_delay(e: &Error, backoff: &mut u64) -> u64 {
    match e.kind() {
        ErrorKind::Auth | ErrorKind::Cert => 1800,
        ErrorKind::RateLimited => 900,
        _ => {
            *backoff = (*backoff * 2).min(300);
            *backoff
        }
    }
}

/// 连接级别的错误：继续用这条连接没有意义，必须往上抛触发重连
fn fatal(e: &Error) -> bool {
    e.is_connection_lost()
        || matches!(e.kind(), ErrorKind::Auth | ErrorKind::Cert | ErrorKind::RateLimited)
}

/// 文件夹级的失败（不存在、不可选、被拒）只跳过这个文件夹，不拖垮整个账号
fn is_folder_error(e: &Error) -> bool {
    !e.is_connection_lost()
        && matches!(e.kind(), ErrorKind::Protocol | ErrorKind::NotFound | ErrorKind::Auth)
}

fn error_status(e: &Error, last_sync: Option<i64>) -> AccountStatus {
    AccountStatus {
        state: AccountState::Error,
        message: Some(e.to_string()),
        kind: Some(e.kind()),
        last_sync,
        ..Default::default()
    }
}

/// 更新状态并通知界面
fn publish(ctx: &Ctx, account_id: &str, status: &Arc<Mutex<AccountStatus>>, s: AccountStatus) {
    *status.lock().unwrap() = s.clone();
    ctx.emit(Event::AccountStatus {
        account_id: account_id.to_string(),
        status: s,
    });
}

/// 以当前状态为底，换上新的状态/文案（保留上次同步时间、新邮件数）
fn restyle(status: &Arc<Mutex<AccountStatus>>, state: AccountState, message: Option<&str>, folder: Option<&str>) -> AccountStatus {
    let cur = status.lock().unwrap();
    AccountStatus {
        state,
        message: message.map(|s| s.to_string()),
        kind: None,
        last_sync: cur.last_sync,
        new_messages: cur.new_messages,
        syncing_folder: folder.map(|s| s.to_string()),
    }
}

/// 把"上次同步时间"记成现在
fn synced_now(status: &Arc<Mutex<AccountStatus>>) {
    status.lock().unwrap().last_sync = Some(crate::db::now());
}

fn poll_interval(account: &Account) -> Duration {
    Duration::from_secs(account.poll_interval_secs.clamp(15, 3600) as u64)
}

fn load_secret(ctx: &Ctx, account_id: &str) -> Option<AccountSecret> {
    let raw = ctx.secrets.get(&crate::secret::key_for(account_id)).ok().flatten()?;
    serde_json::from_str(&raw).ok()
}

/// 垃圾邮件、已删除里的邮件不占空间下载正文
fn worth_bodies(f: &FolderSyncState) -> bool {
    !matches!(f.role, FolderRole::Trash | FolderRole::Junk)
}

fn run(
    account_id: String,
    ctx: Arc<Ctx>,
    rx: Receiver<Cmd>,
    status: Arc<Mutex<AccountStatus>>,
    wake_slot: Arc<Mutex<Option<WakeFlag>>>,
) {
    let mut backoff: u64 = 5;
    let mut idle_disabled = false;
    let mut structure_ok = true;
    let mut last_sync: Option<i64> = None;

    loop {
        let account = match ctx.store.get_account(&account_id) {
            Ok(a) if a.enabled => a,
            _ => break,
        };
        publish(&ctx, &account_id, &status, restyle(&status, AccountState::Connecting, Some("正在连接"), None));

        let Some(secret) = load_secret(&ctx, &account_id) else {
            let e = Error::auth("没有保存授权码，请重新填写");
            publish(&ctx, &account_id, &status, error_status(&e, last_sync));
            if let Flow::Stop = wait_offline(&rx, Duration::from_secs(600)) {
                break;
            }
            continue;
        };

        let mut conn = match imap::connect(&account, secret.imap_password()) {
            Ok(c) => c,
            Err(e) => {
                let delay = retry_delay(&e, &mut backoff);
                tracing::warn!(target: "mailhub_core::sync", account = %account.email, error = %e, retry_in = delay, "连接失败");
                publish(&ctx, &account_id, &status, error_status(&e, last_sync));
                if let Flow::Stop = wait_offline(&rx, Duration::from_secs(delay)) {
                    break;
                }
                continue;
            }
        };
        backoff = 5;
        conn.structure_ok = structure_ok;
        if idle_disabled || !account.idle_enabled {
            conn.idle_supported = false;
        }
        *wake_slot.lock().unwrap() = Some(conn.wake_flag());
        tracing::info!(target: "mailhub_core::sync", account = %account.email, caps = ?conn.capabilities, "已连接");

        let mut w = Worker {
            conn,
            selected: None,
            idle_disabled,
        };
        let outcome = connected(&mut w, &account, &ctx, &rx, &status);
        w.conn.logout();
        *wake_slot.lock().unwrap() = None;
        structure_ok = w.conn.structure_ok;
        idle_disabled = w.idle_disabled;
        last_sync = status.lock().unwrap().last_sync;

        match outcome {
            Ok(Flow::Stop) => break,
            Ok(_) => continue,
            Err(e) => {
                let delay = retry_delay(&e, &mut backoff);
                tracing::warn!(target: "mailhub_core::sync", account = %account.email, error = %e, retry_in = delay, "连接中断");
                publish(&ctx, &account_id, &status, error_status(&e, last_sync));
                if let Flow::Stop = wait_offline(&rx, Duration::from_secs(delay)) {
                    break;
                }
            }
        }
    }
    publish(
        &ctx,
        &account_id,
        &status,
        AccountStatus {
            state: AccountState::Offline,
            last_sync,
            ..Default::default()
        },
    );
}

/// 没连上的时候等一会儿；期间来的命令直接回"离线"（离线操作已经入库，重连后回放）
fn wait_offline(rx: &Receiver<Cmd>, d: Duration) -> Flow {
    let deadline = Instant::now() + d;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Flow::Continue;
        }
        match rx.recv_timeout(left) {
            Ok(Cmd::Stop) => return Flow::Stop,
            Ok(Cmd::Reload) => return Flow::Reload,
            Ok(cmd) => reply_err(cmd, Error::offline("账号未连接，操作已保存，联网后自动同步")),
            Err(RecvTimeoutError::Timeout) => return Flow::Continue,
            Err(RecvTimeoutError::Disconnected) => return Flow::Stop,
        }
    }
}

fn reply_err(cmd: Cmd, e: Error) {
    match cmd {
        Cmd::Sync { reply } => {
            let _ = reply.send(Err(e));
        }
        Cmd::SyncFolder { reply, .. }
        | Cmd::ResyncFolder { reply, .. }
        | Cmd::FetchFull { reply, .. }
        | Cmd::Flag { reply, .. }
        | Cmd::Move { reply, .. }
        | Cmd::Delete { reply, .. }
        | Cmd::Append { reply, .. } => {
            let _ = reply.send(Err(e));
        }
        Cmd::Stop | Cmd::Reload => {}
    }
}

/// 把一次服务器操作的结果回给调用方。连接级别的错误要往上抛（触发重连），
/// 这时回一个"离线"错误，免得调用方干等。
fn finish(reply: oneshot::Sender<Result<()>>, r: Result<()>) -> Result<()> {
    match r {
        Ok(()) => {
            let _ = reply.send(Ok(()));
            Ok(())
        }
        Err(e) if fatal(&e) => {
            let _ = reply.send(Err(Error::offline("连接中断，操作已记录，重连后自动重试")));
            Err(e)
        }
        Err(e) => {
            let _ = reply.send(Err(e));
            Ok(())
        }
    }
}

struct Worker {
    conn: ImapConn,
    selected: Option<String>,
    idle_disabled: bool,
}

impl Worker {
    /// 选中文件夹。总是真的发 SELECT：换文件夹只要一次往返，还能顺带拿到最新计数。
    fn select(&mut self, name: &str) -> Result<Selected> {
        let s = self.conn.select(name)?;
        self.selected = Some(name.to_string());
        Ok(s)
    }

    fn use_idle(&self) -> bool {
        self.conn.idle_supported && !self.idle_disabled
    }
}

/// 连上之后到断开之前的全部工作
fn connected(
    w: &mut Worker,
    account: &Account,
    ctx: &Arc<Ctx>,
    rx: &Receiver<Cmd>,
    status: &Arc<Mutex<AccountStatus>>,
) -> Result<Flow> {
    publish(ctx, &account.id, status, restyle(status, AccountState::Syncing, Some("同步文件夹列表"), None));
    let raw = w.conn.list_folders()?;
    sync_folder_list(ctx, account, &raw)?;
    ctx.emit(Event::FoldersChanged {
        account_id: account.id.clone(),
    });

    publish(ctx, &account.id, status, restyle(status, AccountState::Syncing, Some("同步离线期间的改动"), None));
    replay_pending(w, account, ctx)?;
    if let Some(f) = drain_cmds(w, account, ctx, rx, status)? {
        return Ok(f);
    }

    sync_all(w, account, ctx, status, true)?;
    if let Some(f) = drain_cmds(w, account, ctx, rx, status)? {
        return Ok(f);
    }

    let folders = ctx.store.list_folder_states(&account.id)?;
    let Some(inbox) = folders.iter().find(|f| f.role == FolderRole::Inbox).cloned() else {
        return Err(Error::protocol("服务器没有收件箱"));
    };
    w.select(&inbox.name)?;
    synced_now(status);
    steady(w, account, ctx, rx, status, &inbox, &folders)
}

#[derive(Default)]
struct Delta {
    new_count: u32,
    new_ids: Vec<i64>,
    changed: bool,
}

impl Delta {
    fn merge(&mut self, other: Delta) {
        self.new_count = self.new_count.saturating_add(other.new_count);
        self.new_ids.extend(other.new_ids);
        self.changed |= other.changed;
    }
}

/// 有变化就通知界面；新到的未读邮件单独发一条，给通知和角标用。
/// 已删除、垃圾箱里的不算"新邮件"（多半是别的设备删掉的邮件挪了过来）
fn announce(ctx: &Ctx, account: &Account, folder_id: i64, d: &Delta) {
    if !d.changed {
        return;
    }
    let quiet = |role: Option<FolderRole>| {
        matches!(
            role,
            Some(FolderRole::Sent) | Some(FolderRole::Drafts) | Some(FolderRole::Trash) | Some(FolderRole::Junk)
        )
    };
    let mut msgs = Vec::new();
    for id in d.new_ids.iter().take(20) {
        if let Ok(s) = ctx.store.get_summary(*id) {
            if s.unread && !quiet(s.folder_role) {
                msgs.push(s);
            }
        }
    }
    if !msgs.is_empty() {
        ctx.emit(Event::NewMessages {
            account_id: account.id.clone(),
            messages: msgs,
        });
    }
    ctx.emit(Event::MessagesChanged {
        account_id: account.id.clone(),
        folder_id,
    });
}

/// 同步所有文件夹的邮件头。返回新到的邮件数。
fn sync_all(
    w: &mut Worker,
    account: &Account,
    ctx: &Arc<Ctx>,
    status: &Arc<Mutex<AccountStatus>>,
    full: bool,
) -> Result<u32> {
    let folders = ctx.store.list_folder_states(&account.id)?;
    let mut total_new = 0u32;
    for f in &folders {
        publish(
            ctx,
            &account.id,
            status,
            restyle(status, AccountState::Syncing, Some("正在同步"), Some(&f.display_name)),
        );
        match sync_folder(w, account, ctx, f, Bodies::All, full) {
            Ok(d) => {
                total_new = total_new.saturating_add(d.new_count);
                announce(ctx, account, f.id, &d);
            }
            Err(e) if is_folder_error(&e) => {
                tracing::debug!(target: "mailhub_core::sync", folder = %f.name, error = %e, "跳过文件夹");
            }
            Err(e) => return Err(e),
        }
    }
    status.lock().unwrap().new_messages = total_new;
    Ok(total_new)
}

/// 稳定态：补正文 → IDLE（或轮询）+ 处理命令 + 定期检查
fn steady(
    w: &mut Worker,
    account: &Account,
    ctx: &Arc<Ctx>,
    rx: &Receiver<Cmd>,
    status: &Arc<Mutex<AccountStatus>>,
    inbox: &FolderSyncState,
    folders: &[FolderSyncState],
) -> Result<Flow> {
    let poll = poll_interval(account);

    // 首次同步只带了最近一部分正文，其余趁空闲补齐；每批之间看看有没有命令
    loop {
        if let Some(f) = drain_cmds(w, account, ctx, rx, status)? {
            return Ok(f);
        }
        let mut did = 0usize;
        for f in folders.iter().filter(|f| worth_bodies(f)) {
            publish(ctx, &account.id, status, restyle(status, AccountState::Idle, Some("后台下载邮件正文"), None));
            match download_missing(w, account, ctx, f, BACKFILL) {
                Ok(0) => {}
                Ok(n) => did += n,
                Err(e) if is_folder_error(&e) => {}
                Err(e) => return Err(e),
            }
        }
        if did == 0 {
            break;
        }
    }

    let mut last_full_check = Instant::now();
    loop {
        if let Some(f) = drain_cmds(w, account, ctx, rx, status)? {
            return Ok(f);
        }
        w.select(&inbox.name)?;
        publish(ctx, &account.id, status, restyle(status, AccountState::Idle, None, None));

        let changed = if w.use_idle() {
            match w.conn.idle_wait(poll.min(MAX_IDLE)) {
                Ok(IdleOutcome::Changed) => true,
                Ok(IdleOutcome::TimedOut) => false,
                Ok(IdleOutcome::Unsupported) => {
                    w.idle_disabled = true;
                    false
                }
                Err(e) => {
                    if e.to_string().contains("IDLE 异常") {
                        w.idle_disabled = true;
                    }
                    return Err(e);
                }
            }
        } else {
            // 轮询：等到点就查一遍，中途来命令就先处理
            match rx.recv_timeout(poll) {
                Ok(cmd) => {
                    if let Some(f) = handle_cmd(w, account, ctx, status, cmd)? {
                        return Ok(f);
                    }
                    false
                }
                Err(RecvTimeoutError::Timeout) => true,
                Err(RecvTimeoutError::Disconnected) => return Ok(Flow::Stop),
            }
        };

        // IDLE 期间攒下的命令现在处理
        if let Some(f) = drain_cmds(w, account, ctx, rx, status)? {
            return Ok(f);
        }
        let due = last_full_check.elapsed() >= FULL_CHECK_INTERVAL;
        if changed || due {
            publish(ctx, &account.id, status, restyle(status, AccountState::Syncing, Some("检查新邮件"), None));
            check_folders(w, account, ctx, inbox, due, folders)?;
            synced_now(status);
            last_full_check = Instant::now();
        }
    }
}

/// 处理队列里的所有命令；返回 Stop/Reload 时交给上层
fn drain_cmds(
    w: &mut Worker,
    account: &Account,
    ctx: &Arc<Ctx>,
    rx: &Receiver<Cmd>,
    status: &Arc<Mutex<AccountStatus>>,
) -> Result<Option<Flow>> {
    loop {
        match rx.try_recv() {
            Ok(cmd) => {
                if let Some(f) = handle_cmd(w, account, ctx, status, cmd)? {
                    return Ok(Some(f));
                }
            }
            Err(TryRecvError::Empty) => return Ok(None),
            Err(TryRecvError::Disconnected) => return Ok(Some(Flow::Stop)),
        }
    }
}

/// 做一次服务器操作；成功或服务器明确拒绝后，销掉对应的离线操作记录
fn run_op(
    w: &mut Worker,
    ctx: &Ctx,
    pending_ids: &[i64],
    folder: &str,
    f: impl FnOnce(&mut ImapConn) -> Result<()>,
) -> Result<()> {
    let r = w.select(folder).and_then(|_| f(&mut w.conn));
    if !r.as_ref().err().is_some_and(|e| fatal(e)) {
        for p in pending_ids {
            let _ = ctx.store.delete_pending(*p);
        }
    }
    r
}

fn apply_op(
    w: &mut Worker,
    ctx: &Ctx,
    pending_ids: Vec<i64>,
    folder: &str,
    reply: oneshot::Sender<Result<()>>,
    f: impl FnOnce(&mut ImapConn) -> Result<()>,
) -> Result<()> {
    let r = run_op(w, ctx, &pending_ids, folder, f);
    finish(reply, r)
}

fn folder_state(ctx: &Arc<Ctx>, account: &Account, folder_id: i64) -> Result<FolderSyncState> {
    ctx.store
        .list_folder_states(&account.id)?
        .into_iter()
        .find(|s| s.id == folder_id)
        .ok_or_else(|| Error::general("文件夹不存在"))
}

/// 服务器挪完以后看一眼目标文件夹：本地那条记录是断开 uid 挪过去的，
/// 要靠这次同步把新 uid 认回来，否则紧接着的操作（比如彻底删除）找不到服务器上那封
fn resync_moved(w: &mut Worker, account: &Account, ctx: &Arc<Ctx>, to: &str) -> Result<()> {
    let f = ctx
        .store
        .list_folder_states(&account.id)?
        .into_iter()
        .find(|f| f.name == to);
    let Some(f) = f else {
        return Ok(());
    };
    let d = sync_folder(w, account, ctx, &f, Bodies::Newest(0), false)?;
    announce(ctx, account, f.id, &d);
    Ok(())
}

fn handle_cmd(
    w: &mut Worker,
    account: &Account,
    ctx: &Arc<Ctx>,
    status: &Arc<Mutex<AccountStatus>>,
    cmd: Cmd,
) -> Result<Option<Flow>> {
    match cmd {
        Cmd::Stop => return Ok(Some(Flow::Stop)),
        Cmd::Reload => return Ok(Some(Flow::Reload)),
        Cmd::Sync { reply } => {
            let started = Instant::now();
            publish(ctx, &account.id, status, restyle(status, AccountState::Syncing, Some("正在同步"), None));
            let r = (|| -> Result<u32> {
                replay_pending(w, account, ctx)?;
                let raw = w.conn.list_folders()?;
                sync_folder_list(ctx, account, &raw)?;
                ctx.emit(Event::FoldersChanged {
                    account_id: account.id.clone(),
                });
                sync_all(w, account, ctx, status, true)
            })();
            let elapsed_ms = started.elapsed().as_millis() as u64;
            match r {
                Ok(n) => {
                    synced_now(status);
                    let _ = reply.send(Ok(SyncReport {
                        account_id: account.id.clone(),
                        ok: true,
                        new_messages: n,
                        elapsed_ms,
                        error: None,
                    }));
                }
                Err(e) if fatal(&e) => {
                    let _ = reply.send(Err(Error::offline("连接中断，稍后自动重试")));
                    return Err(e);
                }
                Err(e) => {
                    let _ = reply.send(Ok(SyncReport {
                        account_id: account.id.clone(),
                        ok: false,
                        new_messages: 0,
                        elapsed_ms,
                        error: Some(e.to_string()),
                    }));
                }
            }
        }
        Cmd::SyncFolder { folder_id, reply } => {
            let f = folder_state(ctx, account, folder_id)?;
            let r = sync_folder(w, account, ctx, &f, Bodies::All, true)
                .map(|d| announce(ctx, account, f.id, &d));
            finish(reply, r)?;
        }
        Cmd::ResyncFolder { folder_id, reply } => {
            let f = folder_state(ctx, account, folder_id)?;
            let r = sync_folder(w, account, ctx, &f, Bodies::Newest(0), false)
                .map(|d| announce(ctx, account, f.id, &d));
            finish(reply, r)?;
        }
        Cmd::FetchFull { message_id, reply } => {
            let r = fetch_full(w, ctx, account, message_id);
            finish(reply, r)?;
        }
        Cmd::Flag {
            pending_ids,
            folder,
            uids,
            query,
            reply,
        } => {
            apply_op(w, ctx, pending_ids, &folder, reply, |c| c.uid_store(&uids, &query))?;
        }
        Cmd::Move {
            pending_ids,
            folder,
            uids,
            to,
            reply,
        } => {
            let moved = run_op(w, ctx, &pending_ids, &folder, |c| c.uid_move(&uids, &to));
            // 没挪成就不去看目标文件夹；挪成了但目标文件夹打不开，也不算这次操作失败
            let located = if moved.is_ok() { resync_moved(w, account, ctx, &to) } else { Ok(()) };
            let r = match (moved, located) {
                (m @ Err(_), _) => m,
                (Ok(()), Err(e)) if fatal(&e) => Err(e),
                (Ok(()), _) => Ok(()),
            };
            finish(reply, r)?;
        }
        Cmd::Delete {
            pending_ids,
            folder,
            uids,
            reply,
        } => {
            apply_op(w, ctx, pending_ids, &folder, reply, |c| c.uid_delete(&uids))?;
        }
        Cmd::Append {
            folder,
            flags,
            date,
            raw,
            reply,
        } => {
            let date = date.and_then(|t| chrono::Utc.timestamp_opt(t, 0).single().map(|d| d.fixed_offset()));
            let flag_refs: Vec<&str> = flags.iter().map(|s| s.as_str()).collect();
            let r = w.conn.append(&folder, &flag_refs, date, &raw);
            finish(reply, r)?;
        }
    }
    Ok(None)
}

fn fetch_full(w: &mut Worker, ctx: &Ctx, account: &Account, message_id: i64) -> Result<()> {
    let s = ctx.store.get_summary(message_id)?;
    let Some(uid) = s.uid else {
        return Ok(());
    };
    let folder = ctx.store.get_folder(s.folder_id)?;
    w.select(&folder.name)?;
    let fetched = w.conn.fetch_full(&[uid])?;
    match fetched.first() {
        Some(raw) => store_full(ctx, account, message_id, &raw.raw),
        None => Err(Error::MessageNotFound),
    }
}

/// 定期检查：其它文件夹看 STATUS 有没有变，收件箱直接同步
fn check_folders(
    w: &mut Worker,
    account: &Account,
    ctx: &Arc<Ctx>,
    inbox: &FolderSyncState,
    full: bool,
    folders: &[FolderSyncState],
) -> Result<()> {
    for f in folders.iter().filter(|f| f.id != inbox.id) {
        let st = match w.conn.status(&f.name) {
            Ok(st) => st,
            Err(e) if is_folder_error(&e) => continue,
            Err(e) => return Err(e),
        };
        let local = ctx.store.get_folder(f.id)?;
        let changed = st.uid_next != f.uid_next.unwrap_or(0)
            || st.exists as i64 != local.total
            || (full && local.total > 0);
        if !changed {
            continue;
        }
        match sync_folder(w, account, ctx, f, Bodies::All, full) {
            Ok(d) => announce(ctx, account, f.id, &d),
            Err(e) if is_folder_error(&e) => {
                tracing::debug!(target: "mailhub_core::sync", folder = %f.name, error = %e, "跳过文件夹");
            }
            Err(e) => return Err(e),
        }
    }
    let d = sync_folder(w, account, ctx, inbox, Bodies::All, full)?;
    announce(ctx, account, inbox.id, &d);
    // 还没正文的补几封（刚同步进来的大邮件等）
    for f in folders.iter().filter(|f| worth_bodies(f)) {
        match download_missing(w, account, ctx, f, BACKFILL) {
            Err(e) if is_folder_error(&e) => {}
            Err(e) => return Err(e),
            Ok(_) => {}
        }
    }
    Ok(())
}

/// 自动规则只处理新收到的邮件，已发送/草稿/已删除不是收信
fn should_apply_rules(role: FolderRole) -> bool {
    !matches!(role, FolderRole::Sent | FolderRole::Drafts | FolderRole::Trash)
}

#[derive(Clone, Copy)]
enum Bodies {
    /// 只下载最后 n 封
    Newest(usize),
    All,
}

/// 同步一个文件夹：新邮件头、标记变化、别处删掉的邮件
fn sync_folder(
    w: &mut Worker,
    account: &Account,
    ctx: &Arc<Ctx>,
    f: &FolderSyncState,
    bodies: Bodies,
    full_check: bool,
) -> Result<Delta> {
    let sel = w.select(&f.name)?;

    if f.uid_validity != Some(sel.uid_validity) {
        // 首次同步，或服务器重建了邮箱（UID 全变了）
        if f.uid_validity.is_some() {
            tracing::info!(target: "mailhub_core::sync", folder = %f.name, "UIDVALIDITY 变了，重新同步");
            ctx.store.clear_folder_messages(f.id)?;
        }
        let first = f.uid_validity.is_none();
        let since = (Local::now() - chrono::Duration::days(account.initial_sync_days.max(1) as i64)).date_naive();
        let mut uids = if first {
            match w.conn.uid_search(&format!("SINCE {}", imap::search_date(since))) {
                Ok(v) => v,
                Err(e) if is_folder_error(&e) => w.conn.uid_search("ALL")?,
                Err(e) => return Err(e),
            }
        } else {
            w.conn.uid_search("ALL")?
        };
        if uids.is_empty() && first {
            uids = w.conn.uid_search("ALL")?;
        }
        if uids.len() > MAX_INITIAL {
            uids.drain(..uids.len() - MAX_INITIAL);
        }
        let d = fetch_and_store(w, account, ctx, f, &uids, Bodies::Newest(INITIAL_BODIES), false)?;
        ctx.store.set_folder_sync(f.id, sel.uid_validity, sel.uid_next, true)?;
        ctx.store.set_last_uid(f.id, uids.last().copied().unwrap_or(0))?;
        if f.role == FolderRole::Sent {
            push_local_sent(w, ctx, f)?;
        }
        return Ok(d);
    }

    // 增量：比本地记录的最大 UID 更新的
    let from = f.last_uid.saturating_add(1).max(1);
    let new: Vec<u32> = w
        .conn
        .uid_search(&format!("UID {from}:*"))?
        .into_iter()
        .filter(|u| *u >= from)
        .collect();
    let mut delta = Delta::default();
    if !new.is_empty() {
        // 只有这里算"增量新到的邮件"：本地收信规则只对这批自动生效
        delta.merge(fetch_and_store(
            w,
            account,
            ctx,
            f,
            &new,
            bodies,
            should_apply_rules(f.role),
        )?);
        ctx.store.set_last_uid(f.id, *new.last().unwrap())?;
    }

    let local = ctx.store.get_folder(f.id)?;
    if full_check || sel.exists as i64 != local.total {
        // 别的客户端删了/移走了邮件，或者到期核对标记
        let all = w.conn.uid_search("ALL")?;
        let known: HashSet<u32> = ctx.store.folder_uids(f.id)?.into_iter().map(|(u, _)| u).collect();
        if ctx.store.delete_missing(f.id, &all)? > 0 {
            delta.changed = true;
        }
        let missing: Vec<u32> = all.iter().filter(|u| !known.contains(u)).copied().collect();
        if !missing.is_empty() {
            // 从别的文件夹移进来的、或比首次同步窗口更早的邮件；不算新到邮件，不自动套规则
            delta.merge(fetch_and_store(w, account, ctx, f, &missing, Bodies::Newest(INITIAL_BODIES), false)?);
        }
        if full_check {
            let mut known: Vec<u32> = known.into_iter().collect();
            known.sort_unstable();
            for chunk in known.chunks(imap::UID_CHUNK) {
                for (uid, flags) in w.conn.fetch_flags(chunk)? {
                    ctx.store.set_flags_by_uid(
                        f.id,
                        uid,
                        !imap::has_flag(&flags, "\\Seen"),
                        imap::has_flag(&flags, "\\Flagged"),
                    )?;
                }
            }
        }
    }
    if f.role == FolderRole::Sent {
        push_local_sent(w, ctx, f)?;
    }
    ctx.store.set_folder_sync(f.id, sel.uid_validity, sel.uid_next, true)?;
    Ok(delta)
}

/// 发信时只在本地留了档、服务器"已发送"里还没有的邮件，补一份到服务器上。
/// 主流服务商发信时会自动存一份，那种会被上面的同步认领，走不到这里。
fn push_local_sent(w: &mut Worker, ctx: &Arc<Ctx>, f: &FolderSyncState) -> Result<()> {
    let pending = ctx.store.local_sent(f.id, crate::db::now() - 120)?;
    for (id, path, date) in pending {
        let Ok(raw) = std::fs::read(&path) else {
            tracing::debug!(target: "mailhub_core::sync", path = %path, "已发送留档的原文读不到");
            continue;
        };
        let date = chrono::Utc.timestamp_opt(date, 0).single().map(|d| d.fixed_offset());
        match w.conn.append(&f.name, &["\\Seen"], date, &raw) {
            Ok(()) => {
                let _ = ctx.store.mark_pushed(id);
            }
            Err(e) if fatal(&e) => return Err(e),
            Err(e) => {
                tracing::warn!(target: "mailhub_core::sync", error = %e, "补传已发送邮件失败");
                break;
            }
        }
    }
    Ok(())
}

// ---------- 取邮件并入库 ----------

fn attachments_from_parts(parts: &[PartInfo]) -> Vec<NewAttachment> {
    parts
        .iter()
        .filter(|p| matches!(p.kind, PartKind::Attachment | PartKind::Inline))
        .enumerate()
        .map(|(i, p)| NewAttachment {
            idx: i as i32,
            filename: p.filename.clone().unwrap_or_default(),
            content_type: p.content_type.clone(),
            size: p.size as i64,
            content_id: p.content_id.clone(),
            inline: p.kind == PartKind::Inline,
        })
        .collect()
}

fn attachments_new(atts: &[mime::AttachmentData]) -> Vec<NewAttachment> {
    atts
        .iter()
        .enumerate()
        .map(|(i, a)| NewAttachment {
            idx: i as i32,
            filename: a.filename.clone(),
            content_type: a.content_type.clone(),
            size: a.size as i64,
            content_id: a.content_id.clone(),
            inline: a.inline,
        })
        .collect()
}

fn is_structure_parse_error(e: &Error) -> bool {
    matches!(e, Error::Protocol(msg) if msg.contains("无法解析"))
}

/// 只给大邮件补 BODYSTRUCTURE（小邮件反正整封下载）。个别邮件的结构不合法时，
/// 关掉 BODYSTRUCTURE，重连后大邮件退化为整封下载，不再反复卡死连接。
fn attach_structures(w: &mut Worker, headers: &mut [RawHeaders]) -> Result<()> {
    if !w.conn.structure_ok {
        return Ok(());
    }
    let uids: Vec<u32> = headers
        .iter()
        .filter(|h| h.size > FULL_LIMIT && h.parts.is_empty())
        .map(|h| h.uid)
        .collect();
    if uids.is_empty() {
        return Ok(());
    }
    match w.conn.fetch_structures(&uids) {
        Ok(list) => {
            for (uid, parts) in list {
                if let Some(h) = headers.iter_mut().find(|h| h.uid == uid) {
                    h.parts = parts;
                }
            }
            Ok(())
        }
        Err(e) if is_structure_parse_error(&e) => {
            w.conn.structure_ok = false;
            Err(Error::network("服务器响应无法解析，重连"))
        }
        Err(e) => Err(e),
    }
}

/// 取一批 UID 的邮件头入库。`bodies` 决定哪些新邮件顺带下载正文；
/// `apply_rules` 只在增量新邮件路径为 true，首次同步/补缺不自动套本地规则。
fn fetch_and_store(
    w: &mut Worker,
    account: &Account,
    ctx: &Arc<Ctx>,
    f: &FolderSyncState,
    uids: &[u32],
    bodies: Bodies,
    apply_rules: bool,
) -> Result<Delta> {
    let mut delta = Delta::default();
    if uids.is_empty() {
        return Ok(delta);
    }
    let cutoff = match bodies {
        Bodies::All => 0,
        Bodies::Newest(n) => uids.len().saturating_sub(n),
    };
    let learn_contacts = !matches!(f.role, FolderRole::Sent | FolderRole::Drafts | FolderRole::Trash);
    for (ci, chunk) in uids.chunks(imap::UID_CHUNK).enumerate() {
        let base = ci * imap::UID_CHUNK;
        let mut headers = w.conn.fetch_headers(chunk)?;
        attach_structures(w, &mut headers)?;
        let mut fresh = Vec::new();
        for (k, h) in headers.into_iter().enumerate() {
            let header = mime::parse_header_block(&h.header);
            let mut m = mime::new_message_from_headers(
                &account.id,
                f.id,
                h.uid,
                &h.flags,
                h.internal_date,
                h.size,
                &header,
                attachments_from_parts(&h.parts),
            );
            if !m.has_attachments && mime::header_suggests_attachments(&h.header) {
                m.has_attachments = true;
            }
            let (id, is_new) = ctx.store.upsert_message(&m)?;
            delta.changed = true;
            if !is_new {
                continue;
            }
            delta.new_count += 1;
            delta.new_ids.push(id);
            // 通讯录自动学习：记下联系过的发件人
            if learn_contacts
                && !header.from.email.is_empty()
                && !header.from.email.eq_ignore_ascii_case(&account.email)
            {
                // 只有新增自动联系人才需要同步；老联系人的来往统计只记本机，不触发上传
                if let Ok(true) =
                    ctx.store
                        .touch_sender(&header.from.email, &header.from.name, h.internal_date)
                {
                    ctx.mark_online_dirty();
                }
            }
            if base + k >= cutoff {
                fresh.push((id, h));
            }
        }
        if !fresh.is_empty() {
            download_bodies(w, ctx, account, &fresh)?;
            if apply_rules {
                // 正文/附件信息落库后再匹配条件；规则出错不能拖垮收信
                let now = crate::db::now();
                for (id, _) in &fresh {
                    match ctx.store.apply_rules_to_message(*id, now) {
                        Ok(n) if n > 0 => ctx.mark_online_dirty(),
                        Ok(_) => {}
                        Err(e) => tracing::warn!(
                            target: "mailhub_core::sync",
                            message_id = *id,
                            error = %e,
                            "应用本地收信规则失败"
                        ),
                    }
                }
            }
        }
    }
    Ok(delta)
}

/// 下载新邮件正文：小的整封取，大的只取文本部分
fn download_bodies(w: &mut Worker, ctx: &Arc<Ctx>, account: &Account, items: &[(i64, RawHeaders)]) -> Result<()> {
    let small: Vec<(i64, u32)> = items.iter().filter(|it| it.1.size <= FULL_LIMIT).map(|it| (it.0, it.1.uid)).collect();
    if !small.is_empty() {
        let uids: Vec<u32> = small.iter().map(|it| it.1).collect();
        for raw in w.conn.fetch_full(&uids)? {
            if let Some(it) = small.iter().find(|it| it.1 == raw.uid) {
                store_or_mark(ctx, account, it.0, &raw.raw);
            }
        }
    }
    for (id, h) in items.iter().filter(|it| it.1.size > FULL_LIMIT) {
        if w.conn.structure_ok && !h.parts.is_empty() {
            store_text_only(w, ctx, *id, h)?;
        } else {
            fetch_one_full(w, ctx, account, *id, h.uid)?;
        }
    }
    Ok(())
}

/// 没拿到可用 BODYSTRUCTURE 的大邮件只能整封取；一次一封，避免单条响应过大。
fn fetch_one_full(w: &mut Worker, ctx: &Arc<Ctx>, account: &Account, id: i64, uid: u32) -> Result<()> {
    let fetched = w.conn.fetch_full(&[uid])?;
    match fetched.iter().find(|r| r.uid == uid) {
        Some(raw) => store_or_mark(ctx, account, id, &raw.raw),
        None => {
            let _ = ctx.store.set_body(id, "", "", true, None, &[]);
        }
    }
    Ok(())
}

/// 整封入库；解析不了就标成"已下载"的空正文，免得后台反复重试
fn store_or_mark(ctx: &Ctx, account: &Account, id: i64, raw: &[u8]) {
    if let Err(e) = store_full(ctx, account, id, raw) {
        tracing::debug!(target: "mailhub_core::sync", error = %e, "解析整封邮件失败");
        let _ = ctx.store.set_body(id, "", "", true, None, &[]);
    }
}

/// 整封入库：原文落盘 + 正文 + 附件信息
pub fn store_full(ctx: &Ctx, account: &Account, id: i64, raw: &[u8]) -> Result<()> {
    let parsed = mime::parse_full(raw)?;
    let path = ctx.paths.eml_path(&account.id, id);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, raw)?;
    let html = mime::prepare_html(&parsed.body_html, id);
    ctx.store.set_body(
        id,
        &parsed.body_text,
        &html,
        true,
        Some(&path.to_string_lossy()),
        &attachments_new(&parsed.attachments),
    )
}

/// 大邮件：只取 text/plain、text/html 部分，附件信息来自 BODYSTRUCTURE
fn store_text_only(w: &mut Worker, ctx: &Arc<Ctx>, id: i64, h: &RawHeaders) -> Result<()> {
    let text_parts: Vec<&PartInfo> = h
        .parts
        .iter()
        .filter(|p| matches!(p.kind, PartKind::Text | PartKind::Html))
        .collect();
    let numbers: Vec<String> = text_parts.iter().map(|p| p.number.clone()).collect();
    let mut text = String::new();
    let mut html = String::new();
    if !numbers.is_empty() {
        for (number, bytes) in w.conn.fetch_parts(h.uid, &numbers)? {
            if let Some(p) = text_parts.iter().find(|p| p.number == number) {
                let decoded = mime::decode_part(&p.content_type, p.charset.as_deref(), &p.encoding, &bytes);
                if p.kind == PartKind::Html {
                    html = decoded;
                } else {
                    text = decoded;
                }
            }
        }
    }
    if text.is_empty() && !html.is_empty() {
        text = text::html_to_text(&html);
    }
    ctx.store.set_body(
        id,
        &text,
        &mime::prepare_html(&html, id),
        true,
        None,
        &attachments_from_parts(&h.parts),
    )
}

/// 补下载一个文件夹里还没正文的邮件。返回这批处理了多少封（服务器上已经没有的也算）。
fn download_missing(w: &mut Worker, account: &Account, ctx: &Arc<Ctx>, f: &FolderSyncState, batch: i64) -> Result<usize> {
    let pending = ctx.store.undownloaded(f.id, batch)?;
    let count = pending.len();
    if pending.is_empty() {
        return Ok(0);
    }
    w.select(&f.name)?;
    let mut small = Vec::new();
    let mut large = Vec::new();
    for (id, uid) in pending {
        let size = ctx.store.get_summary(id).map(|s| s.size).unwrap_or(0);
        if size <= FULL_LIMIT as i64 {
            small.push((id, uid));
        } else {
            large.push((id, uid));
        }
    }
    if !small.is_empty() {
        let uids: Vec<u32> = small.iter().map(|it| it.1).collect();
        let fetched = w.conn.fetch_full(&uids)?;
        for (id, uid) in &small {
            match fetched.iter().find(|r| r.uid == *uid) {
                Some(raw) => store_or_mark(ctx, account, *id, &raw.raw),
                None => {
                    let _ = ctx.store.set_body(*id, "", "", true, None, &[]);
                }
            }
        }
    }
    if !large.is_empty() {
        let uids: Vec<u32> = large.iter().map(|it| it.1).collect();
        let mut headers = w.conn.fetch_headers(&uids)?;
        attach_structures(w, &mut headers)?;
        for (id, uid) in &large {
            match headers.iter().find(|h| h.uid == *uid) {
                Some(h) if w.conn.structure_ok && !h.parts.is_empty() => {
                    if let Err(e) = store_text_only(w, ctx, *id, h) {
                        if fatal(&e) {
                            return Err(e);
                        }
                        tracing::debug!(target: "mailhub_core::sync", error = %e, "下载正文失败");
                        let _ = ctx.store.set_body(*id, "", "", true, None, &[]);
                    }
                }
                Some(_) => fetch_one_full(w, ctx, account, *id, *uid)?,
                None => {
                    let _ = ctx.store.set_body(*id, "", "", true, None, &[]);
                }
            }
        }
    }
    Ok(count)
}

// ---------- 目录与离线操作 ----------

fn sync_folder_list(ctx: &Arc<Ctx>, account: &Account, raw: &[RawFolder]) -> Result<()> {
    // 服务器偶尔只回一部分，这时不能把本地文件夹清掉
    let complete = raw.iter().any(|f| f.name.eq_ignore_ascii_case("INBOX"));
    let mut names = Vec::with_capacity(raw.len());
    for (i, f) in raw.iter().enumerate() {
        names.push(f.name.clone());
        let delimiter = if f.delimiter.is_empty() { "/" } else { f.delimiter.as_str() };
        let attrs: Vec<&str> = f.attrs.iter().map(|s| s.as_str()).collect();
        let display = display_name_for(&f.name, delimiter);
        let role = infer_role(&f.name, &display, &attrs, delimiter);
        ctx.store.upsert_folder(&account.id, &f.name, &display, role, delimiter, folder_sort(role, i))?;
    }
    if complete {
        ctx.store.remove_missing_folders(&account.id, &names)?;
    }
    Ok(())
}

fn display_name_for(name: &str, delimiter: &str) -> String {
    let decoded = crate::mutf7::decode(name);
    if decoded.eq_ignore_ascii_case("INBOX") {
        return decoded;
    }
    crate::mutf7::leaf(&decoded, delimiter)
}

fn folder_sort(role: FolderRole, index: usize) -> i32 {
    match role {
        FolderRole::Inbox => 0,
        FolderRole::Junk => 1,
        FolderRole::Drafts => 2,
        FolderRole::Sent => 3,
        FolderRole::Archive => 4,
        FolderRole::Other => 50 + index as i32,
        FolderRole::Trash => 90,
    }
}

/// 把断网期间攒下的操作按顺序补做掉
fn replay_pending(w: &mut Worker, account: &Account, ctx: &Arc<Ctx>) -> Result<()> {
    for op in ctx.store.list_pending(&account.id)? {
        let Ok(folder) = ctx.store.get_folder(op.folder_id) else {
            let _ = ctx.store.delete_pending(op.id);
            continue;
        };
        let r = (|| -> Result<()> {
            w.select(&folder.name)?;
            match op.op["type"].as_str().unwrap_or("") {
                "flags" => w.conn.uid_store(&[op.uid], op.op["query"].as_str().unwrap_or("")),
                "move" => w.conn.uid_move(&[op.uid], op.op["to"].as_str().unwrap_or("")),
                "delete" => w.conn.uid_delete(&[op.uid]),
                _ => Ok(()),
            }
        })();
        match r {
            Ok(()) => {
                let _ = ctx.store.delete_pending(op.id);
            }
            Err(e) if fatal(&e) => return Err(e),
            Err(e) => {
                // 服务器明确拒绝（邮件已被删等）：丢掉这条，别卡住后面的
                tracing::warn!(target: "mailhub_core::sync", error = %e, "离线操作无法回放，丢弃");
                let _ = ctx.store.delete_pending(op.id);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names_and_sort() {
        assert_eq!(display_name_for("INBOX", "/"), "INBOX");
        assert_eq!(display_name_for("&XfJT0ZAB-", "/"), "已发送");
        assert_eq!(display_name_for("&UXZO1mWHTvZZOQ-", "."), "其他文件夹");
        assert_eq!(display_name_for("Archives/2026", "/"), "2026");
        assert_eq!(folder_sort(FolderRole::Inbox, 3), 0);
        assert!(folder_sort(FolderRole::Trash, 1) > folder_sort(FolderRole::Other, 7));
    }

    #[test]
    fn folder_errors_do_not_kill_account() {
        assert!(is_folder_error(&Error::protocol("服务器拒绝命令: Mailbox does not exist")));
        assert!(!is_folder_error(&Error::network("连接已断开")));
        assert!(!is_folder_error(&Error::cert("x")));
        assert!(fatal(&Error::auth("x")));
        assert!(fatal(&Error::network("x")));
        assert!(!fatal(&Error::protocol("x")));
    }

    #[test]
    fn retry_waits_longer_for_auth() {
        let mut b = 5;
        assert_eq!(retry_delay(&Error::auth("x"), &mut b), 1800);
        assert_eq!(retry_delay(&Error::network("x"), &mut b), 10);
        assert_eq!(retry_delay(&Error::network("x"), &mut b), 20);
    }

    #[test]
    fn auto_rules_skip_sent_drafts_trash() {
        assert!(should_apply_rules(FolderRole::Inbox));
        assert!(should_apply_rules(FolderRole::Other));
        assert!(should_apply_rules(FolderRole::Archive));
        assert!(!should_apply_rules(FolderRole::Sent));
        assert!(!should_apply_rules(FolderRole::Drafts));
        assert!(!should_apply_rules(FolderRole::Trash));
    }
}
