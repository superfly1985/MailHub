//! 云端账号（设置里的「云端账号」）：本地注册/登录用户名 + 密码，登录后自动把
//! 账号、通讯录资料、邮件组、本地文件夹、规则、归类、设置偏好备份到自己的备份服务器，
//! 换电脑登录同一账号就能同步回来；分栏比例、折叠账号等界面状态和联系人来往统计只存本机。
//! 零知识不变：密码不出本机——客户端用 PBKDF2(密码, 盐) 派生 auth_key 发给
//! 服务器，服务器只存它的哈希当登录凭证；备份密文仍然用密码直接加密。
//!
//! 账号、通讯录、邮件组、本地文件夹、规则、归类、设置偏好变动后由 OnlineWorker 防抖上传；待上传标记落库，启动后自动补传；多端同步靠版本基线：
//! 上传带上自己见过的最新版本，云端有没见过的版本就先合并再推。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use pbkdf2::pbkdf2_hmac;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Sha256;

use crate::db;
use crate::error::{Error, Result};
use crate::httpc;
use crate::sync::Ctx;

use super::backup::{decrypt_backup, encrypt_backup, restore_backup_data, BackupData};
use super::{Service, SyncManager};

/// 自建备份服务的默认地址；MAILHUB_BACKUP_URL 可以整个换掉（自托管/测试）
const DEFAULT_SERVER: &str = "https://mailhub-backup.meta-qa.cn";
/// 会话令牌（服务器签发，30 天有效）和加密密码都在系统凭据库里
const KEY_TOKEN: &str = "cloud:token";
const KEY_PASSWORD: &str = "cloud:password";
/// 旧版「恢复密钥」方案的遗留秘密键，启动检测到旧绑定时清掉
const LEGACY_KEY_RECOVERY: &str = "online:recovery_key";
const LEGACY_KEY_PASSWORD: &str = "online:password";
/// settings 表里存云端账号状态的 key
const KV_STATE: &str = "online";
/// 与服务器约定的密文上限一致（mailhub-backupd 的 MAX_BLOB）
const MAX_BLOB: usize = 2 * 1024 * 1024;
/// 上传/下载等大动作的读超时；状态探测要短，别让界面等
const OP_TIMEOUT: Duration = Duration::from_secs(30);
const PING_TIMEOUT: Duration = Duration::from_secs(6);
/// 自动上传的防抖窗口：worker 每 60 秒看一次脏标记
const WORKER_TICK: Duration = Duration::from_secs(60);
/// auth_key 派生的 PBKDF2 迭代次数，和备份密文的加密强度保持一致
const AUTH_ROUNDS: u32 = 120_000;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OnlineState {
    #[serde(default)]
    pub enabled: bool,
    /// 实际在用的服务地址（注册/登录时定下来，之后不再漂移）
    #[serde(default)]
    pub server: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub user_id: String,
    #[serde(default)]
    pub registered_at: i64,
    #[serde(default)]
    pub last_upload_at: i64,
    /// 本地已消化（合并进本机）的最新云端版本；上传用它当基线
    #[serde(default)]
    pub last_version: i64,
    #[serde(default)]
    pub last_bytes: i64,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub fail_count: u32,
    /// 会话失效（过期/被改密码吊销）后置位：不再自动重试，等用户重新登录
    #[serde(default)]
    pub needs_relogin: bool,
}

pub(crate) fn load_state(ctx: &Ctx) -> Result<OnlineState> {
    let raw = ctx.store.get_kv(KV_STATE)?;
    let st: OnlineState = raw.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    // 旧版「备份 ID + 恢复密钥」绑定：新协议下服务器数据已整体作废，
    // 这里一次性清掉旧秘密并复位状态（保留服务器地址），等价于未登录
    if st.enabled && st.username.is_empty() {
        for k in [LEGACY_KEY_RECOVERY, LEGACY_KEY_PASSWORD, KEY_TOKEN] {
            let _ = ctx.secrets.delete(k);
        }
        let st = OnlineState { server: st.server.clone(), ..Default::default() };
        save_state(ctx, &st)?;
        return Ok(st);
    }
    Ok(st)
}

pub(crate) fn save_state(ctx: &Ctx, st: &OnlineState) -> Result<()> {
    ctx.store.set_kv(KV_STATE, &serde_json::to_string(st)?)
}

pub(crate) fn server_base(st: &OnlineState) -> String {
    if !st.server.trim().is_empty() {
        return st.server.trim().trim_end_matches('/').to_string();
    }
    std::env::var("MAILHUB_BACKUP_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .unwrap_or_else(|| DEFAULT_SERVER.to_string())
}

fn session_token(ctx: &Ctx) -> Result<String> {
    ctx.secrets
        .get(KEY_TOKEN)?
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::config("云端登录已过期，请重新登录"))
}

fn auth_header(ctx: &Ctx) -> Result<String> {
    Ok(format!("Bearer {}", session_token(ctx)?))
}

/// 命中 401 就把状态标记成需要重新登录，自动重试到此为止
fn mark_needs_relogin(ctx: &Ctx) -> Error {
    if let Ok(mut st) = load_state(ctx) {
        st.needs_relogin = true;
        let _ = save_state(ctx, &st);
    }
    Error::config("云端登录已过期，请重新登录")
}

fn check_username(name: &str) -> Result<()> {
    let n = name.trim();
    let len_ok = (2..=32).contains(&n.chars().count());
    let chars_ok = n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '@'));
    if !len_ok || !chars_ok {
        return Err(Error::config("用户名要 2-32 位，只能是字母、数字和 . _ - @"));
    }
    Ok(())
}

fn check_password(password: &str) -> Result<()> {
    if password.trim().chars().count() < 6 {
        return Err(Error::config("密码至少 6 位，太短保护不住授权码"));
    }
    Ok(())
}

/// 登录凭证：PBKDF2-HMAC-SHA256(密码, 盐)。盐是随机 32 位 hex，注册/改密码时
/// 本地生成；登录时从服务器按用户名取回。auth_key 的哈希存在服务器上
fn derive_auth_key(password: &str, salt: &str, iters: u32) -> String {
    let mut out = [0u8; 32];
    pbkdf2_hmac::<Sha256>(password.as_bytes(), salt.as_bytes(), iters, &mut out);
    let mut s = String::with_capacity(64);
    for b in out {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

fn random_salt() -> String {
    let mut buf = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut buf);
    let mut s = String::with_capacity(32);
    for b in buf {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// 探测服务器在线状态。失败不报错，把 reachable=false 交出去
fn probe(base: &str) -> Value {
    let mut out = json!({ "reachable": false });
    match httpc::request("GET", &format!("{base}/health"), &[], None, PING_TIMEOUT) {
        Ok(resp) => match resp.error_for_status().and_then(|r| serde_json::from_slice::<Value>(&r.body).map_err(Error::from)) {
            Ok(h) => {
                out["reachable"] = json!(true);
                out["invite_required"] = h["invite_required"].clone();
                out["server_info"] = h;
            }
            Err(e) => out["error"] = json!(e.to_string()),
        },
        Err(e) => out["error"] = json!(e.to_string()),
    }
    out
}

/// 上传一份当前快照（prune=true 时让服务器清掉历史版本，改密码用）。
/// `password_override` 给改密码流程用：新 blob 必须用新密码加密，而这时
/// 凭据库里存的还是旧密码。成功后把本地状态里的上传记录刷新。
///
/// 多台电脑登录同一账号：上传带基线版本（我见过的最新版），服务器发现基线
/// 落后就回 409；这时先拉云端最新版合并进本地（账号按邮箱归并、通讯录并集），
/// 让这份快照把两边的数据都带上再推。判定看服务器的版本号，不看各机器的时钟。
fn upload_current(ctx: &Ctx, sync: &SyncManager, prune: bool, password_override: Option<&str>) -> Result<Value> {
    let st = load_state(ctx)?;
    if !st.enabled || st.username.is_empty() {
        return Err(Error::config("还没有登录云端账号"));
    }
    let base = server_base(&st);
    let auth = auth_header(ctx)?;
    let stored_password = ctx
        .secrets
        .get(KEY_PASSWORD)?
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::config("云端密码丢失，请重新登录"))?;
    let encrypt_password = password_override.unwrap_or(&stored_password);

    let mut seen = st.last_version.max(0);
    for _ in 0..3 {
        // 云端有本地没见过的版本：先合并（解密用存好的旧密码——改密码场景下
        // 云端旧版本正是旧密码加密的）。快照必须在合并之后再收集，
        // 这样推上去的内容才带着两边的最新数据，不会把云端顶掉
        let latest = latest_version(ctx, &base, &auth)?;
        if latest > seen {
            merge_latest(ctx, sync, &base, &auth, &stored_password)?;
            seen = latest;
        }
        let (data, _) = super::backup::collect_backup_data(ctx)?;
        let plain = serde_json::to_vec(&data)?;
        let blob = encrypt_backup(&plain, encrypt_password)?;
        // 快照先压缩再加密，服务器只看最终密文大小
        if blob.len() > MAX_BLOB {
            return Err(Error::general(
                "云端备份压缩加密后仍超过 2MB 上限，先清理一下不需要的账号、本地文件夹归类或规则",
            ));
        }
        let url = if prune { format!("{base}/v1/backup?base={seen}&prune=1") } else { format!("{base}/v1/backup?base={seen}") };
        let resp = httpc::request(
            "PUT",
            &url,
            &[("Authorization", &auth), ("Content-Type", "application/octet-stream")],
            Some(&blob),
            OP_TIMEOUT,
        )?;
        if resp.status == 401 {
            return Err(mark_needs_relogin(ctx));
        }
        if resp.status == 409 {
            // 查完最新版到推送之间又有人传了：重新对齐基线再来一轮
            seen = latest_version(ctx, &base, &auth)?;
            continue;
        }
        let v: Value = serde_json::from_slice(&resp.error_for_status()?.body)?;
        let mut st = load_state(ctx)?;
        st.last_upload_at = db::now();
        st.last_version = v["version"].as_i64().unwrap_or(0);
        st.last_bytes = v["size"].as_i64().unwrap_or(blob.len() as i64);
        st.last_error = None;
        st.fail_count = 0;
        save_state(ctx, &st)?;
        return Ok(v);
    }
    Err(Error::general("云端版本一直在变，稍后再试一次上传"))
}

/// 服务器上最新的版本号（/v1/me 的 latest_version）
fn latest_version(ctx: &Ctx, base: &str, auth: &str) -> Result<i64> {
    let resp = httpc::request("GET", &format!("{base}/v1/me"), &[("Authorization", auth)], None, OP_TIMEOUT)?;
    if resp.status == 401 {
        return Err(mark_needs_relogin(ctx));
    }
    let v: Value = serde_json::from_slice(&resp.error_for_status()?.body)?;
    Ok(v["latest_version"].as_i64().unwrap_or(0))
}

/// 拉云端最新备份并合并进本地数据库
fn merge_latest(ctx: &Ctx, sync: &SyncManager, base: &str, auth: &str, password: &str) -> Result<()> {
    let resp = httpc::request("GET", &format!("{base}/v1/backup"), &[("Authorization", auth)], None, OP_TIMEOUT)?;
    if resp.status == 401 {
        return Err(mark_needs_relogin(ctx));
    }
    let data: BackupData = serde_json::from_slice(&decrypt_backup(&resp.error_for_status()?.body, password)?)?;
    restore_backup_data(ctx, sync, data)?;
    Ok(())
}

fn pending_marker(ctx: &Ctx) -> Option<String> {
    ctx.store
        .get_kv(crate::sync::worker::ONLINE_DIRTY_KEY)
        .ok()
        .flatten()
        .filter(|s| !s.is_empty())
}

/// 上传成功后只清掉这轮开始时的标记；上传期间若有新改动会写成新标记，留到下一轮
fn upload_and_clear(ctx: &Ctx, sync: &SyncManager, marker: Option<String>) -> Result<Value> {
    let v = upload_current(ctx, sync, false, None)?;
    if let Some(m) = marker {
        let _ = ctx
            .store
            .clear_kv_if(crate::sync::worker::ONLINE_DIRTY_KEY, &m);
    }
    Ok(v)
}

/// 快照内容变过之后由各改动点（或同步线程）调一下；worker 会挑空上传
pub struct OnlineWorker {
    ctx: Arc<Ctx>,
    sync: Arc<SyncManager>,
    stop: AtomicBool,
}

impl OnlineWorker {
    pub fn spawn(ctx: Arc<Ctx>, sync: Arc<SyncManager>) -> Arc<Self> {
        // 上次退出前有没传完的改动：启动后马上补传，不用等第一个 60 秒周期
        let pending = pending_marker(&ctx).is_some();
        if pending {
            ctx.online_dirty.store(true, Ordering::Relaxed);
        }
        let w = Arc::new(Self { ctx, sync, stop: AtomicBool::new(false) });
        let w2 = Arc::clone(&w);
        let _ = std::thread::Builder::new().name("online-backup".into()).spawn(move || w2.run(pending));
        w
    }

    #[cfg(test)]
    pub(crate) fn is_dirty(&self) -> bool {
        self.ctx.online_dirty.load(Ordering::Relaxed)
    }

    pub(crate) fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    fn run(&self, mut immediate: bool) {
        // 一秒一粒度地睡，停机指令不用等满一分钟
        let ticks = (WORKER_TICK.as_secs() as u32).max(1);
        loop {
            if immediate {
                immediate = false;
            } else {
                for _ in 0..ticks {
                    if self.stop.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
            if !self.ctx.online_dirty.swap(false, Ordering::SeqCst) {
                continue;
            }
            let st = match load_state(&self.ctx) {
                Ok(s) => s,
                Err(_) => continue,
            };
            // 需要重新登录时别再空转重试，等用户处理；持久标记留着，登录后还能补
            if !st.enabled || st.username.is_empty() || st.needs_relogin {
                continue;
            }
            let marker = pending_marker(&self.ctx);
            match upload_and_clear(&self.ctx, &self.sync, marker) {
                Ok(_) => {}
                Err(e) => {
                    // 失败：记下次数和原因给界面提示，保持脏标记下个周期接着试
                    if let Ok(mut st) = load_state(&self.ctx) {
                        st.fail_count += 1;
                        st.last_error = Some(e.to_string());
                        let _ = save_state(&self.ctx, &st);
                    }
                    self.ctx.mark_online_dirty();
                }
            }
        }
    }
}

impl Service {
    pub(crate) fn mark_online_dirty(&self) {
        self.ctx.mark_online_dirty();
    }

    fn require_logged_in(&self) -> Result<OnlineState> {
        let st = load_state(&self.ctx)?;
        if !st.enabled || st.username.is_empty() {
            return Err(Error::config("还没有登录云端账号"));
        }
        Ok(st)
    }

    /// 本地状态 +（可选）服务器探测。界面轮询这个接口画状态卡和失败提示
    pub fn online_status(&self, ping: bool) -> Result<Value> {
        let st = load_state(&self.ctx)?;
        let base = server_base(&st);
        let logged_in = st.enabled
            && !st.username.is_empty()
            && matches!(self.ctx.secrets.get(KEY_TOKEN), Ok(Some(t)) if !t.is_empty());
        let mut v = json!({
            "enabled": st.enabled,
            "logged_in": logged_in,
            "server": base,
            "username": st.username,
            "user_id": st.user_id,
            "registered_at": st.registered_at,
            "last_upload_at": st.last_upload_at,
            "last_version": st.last_version,
            "last_bytes": st.last_bytes,
            "last_error": st.last_error,
            "fail_count": st.fail_count,
            "needs_relogin": st.needs_relogin,
            "has_password": matches!(self.ctx.secrets.get(KEY_PASSWORD), Ok(Some(p)) if !p.is_empty()),
        });
        if ping {
            let probe = probe(&base);
            v["reachable"] = probe["reachable"].clone();
            v["invite_required"] = probe.get("invite_required").cloned().unwrap_or(Value::Null);
            v["server_info"] = probe.get("server_info").cloned().unwrap_or(Value::Null);
            v["probe_error"] = probe.get("error").cloned().unwrap_or(Value::Null);
        }
        Ok(v)
    }

    /// 注册云端账号并立刻上传第一份。盐和 auth_key 都在本地算好，
    /// 服务器只收 auth_key（它存哈希当凭证），密码本体不出本机
    pub fn online_register(&self, username: &str, password: &str, invite: Option<&str>) -> Result<Value> {
        let username = username.trim();
        check_username(username)?;
        check_password(password)?;
        let base = server_base(&load_state(&self.ctx)?);
        let salt = random_salt();
        let body = serde_json::to_vec(&json!({
            "username": username,
            "salt": salt,
            "kdf_iters": AUTH_ROUNDS,
            "auth_key": derive_auth_key(password, &salt, AUTH_ROUNDS),
            "invite": invite.unwrap_or(""),
        }))?;
        let resp = httpc::request(
            "POST",
            &format!("{base}/v1/register"),
            &[("Content-Type", "application/json")],
            Some(&body),
            OP_TIMEOUT,
        )?
        .error_for_status()?;
        let v: Value = serde_json::from_slice(&resp.body)?;
        let token = v["token"].as_str().unwrap_or_default().to_string();
        let user_id = v["user_id"].as_str().unwrap_or_default().to_string();
        if token.is_empty() || user_id.is_empty() {
            return Err(Error::protocol("服务器返回的注册结果不完整"));
        }
        self.ctx.secrets.set(KEY_TOKEN, &token)?;
        self.ctx.secrets.set(KEY_PASSWORD, password.trim())?;
        save_state(
            &self.ctx,
            &OnlineState {
                enabled: true,
                server: base,
                username: username.to_string(),
                user_id,
                registered_at: db::now(),
                // 新账号：云端从零开始，第一份直接推
                last_version: 0,
                ..Default::default()
            },
        )?;
        // 第一份立刻传；失败不推翻注册（状态里能看到 last_error）
        let marker = pending_marker(&self.ctx);
        let upload = upload_and_clear(&self.ctx, &self.sync, marker)
            .map(|v| json!({ "version": v["version"], "size": v["size"] }))
            .unwrap_or_else(|e| json!({ "error": e.to_string() }));
        Ok(json!({
            "user_id": v["user_id"],
            "username": username,
            "max_versions": v["max_versions"],
            "upload": upload,
        }))
    }

    /// 登录已有账号：先按用户名取盐，本地派生 auth_key 再换会话令牌。
    /// 同一账号在本机重新登录（如会话过期）保留同步进度；换新设备登录
    /// 记 0——第一次上传会先拉云端合并，不会把云端旧数据顶掉
    pub fn online_login(&self, username: &str, password: &str) -> Result<Value> {
        let username = username.trim();
        check_username(username)?;
        check_password(password)?;
        let prev = load_state(&self.ctx)?;
        let base = server_base(&prev);
        let resp = httpc::request(
            "GET",
            &format!("{base}/v1/login/params?username={username}"),
            &[],
            None,
            OP_TIMEOUT,
        )?;
        // 服务器防枚举：没注册的用户名和参数缺失回同一个 404。参数是我们自己拼的，
        // 走到这里 404 只可能是「没注册」，照原文显示「参数缺失」用户根本看不懂
        if resp.status == 404 {
            return Err(Error::config("这个用户名还没注册，先在设置里「注册云端账号」"));
        }
        let resp = resp.error_for_status()?;
        let params: Value = serde_json::from_slice(&resp.body)?;
        let salt = params["salt"].as_str().unwrap_or_default().to_string();
        let iters = params["kdf_iters"].as_u64().unwrap_or(0) as u32;
        if salt.is_empty() || iters == 0 {
            return Err(Error::protocol("服务器返回的登录参数不完整"));
        }
        let body = serde_json::to_vec(&json!({ "username": username, "auth_key": derive_auth_key(password, &salt, iters) }))?;
        let resp = httpc::request(
            "POST",
            &format!("{base}/v1/login"),
            &[("Content-Type", "application/json")],
            Some(&body),
            OP_TIMEOUT,
        )?
        .error_for_status()?;
        let v: Value = serde_json::from_slice(&resp.body)?;
        let token = v["token"].as_str().unwrap_or_default().to_string();
        let user_id = v["user_id"].as_str().unwrap_or_default().to_string();
        if token.is_empty() || user_id.is_empty() {
            return Err(Error::protocol("服务器返回的登录结果不完整"));
        }
        self.ctx.secrets.set(KEY_TOKEN, &token)?;
        self.ctx.secrets.set(KEY_PASSWORD, password.trim())?;
        let same = prev.enabled && prev.username == username;
        save_state(
            &self.ctx,
            &OnlineState {
                enabled: true,
                server: base,
                username: username.to_string(),
                user_id,
                registered_at: if same { prev.registered_at } else { db::now() },
                last_upload_at: if same { prev.last_upload_at } else { 0 },
                last_version: if same { prev.last_version } else { 0 },
                last_bytes: if same { prev.last_bytes } else { 0 },
                needs_relogin: false,
                fail_count: 0,
                last_error: None,
            },
        )?;
        Ok(json!({ "user_id": v["user_id"], "username": username, "max_versions": v["max_versions"] }))
    }

    /// 退出登录：吊销本机会话令牌，云端账号和数据不动。
    /// 保留用户名和同步进度，重新登录后接着走
    pub fn online_logout(&self) -> Result<Value> {
        let st = load_state(&self.ctx)?;
        if st.enabled {
            let auth = self.ctx.secrets.get(KEY_TOKEN).ok().flatten().map(|t| format!("Bearer {t}"));
            if let Some(auth) = auth {
                let _ = httpc::request("POST", &format!("{}/v1/logout", server_base(&st)), &[("Authorization", &auth)], None, OP_TIMEOUT);
            }
        }
        self.ctx.secrets.delete(KEY_TOKEN)?;
        save_state(&self.ctx, &OnlineState { enabled: false, needs_relogin: false, ..st })?;
        Ok(json!({ "ok": true }))
    }

    /// 手动触发一次上传
    pub fn online_upload(&self) -> Result<Value> {
        let marker = pending_marker(&self.ctx);
        upload_and_clear(&self.ctx, &self.sync, marker)
    }

    /// 用新密码重加密当前数据并上传，?prune=1 让服务器清掉旧密码加密的历史版本；
    /// 然后换登录凭证（新盐 + 新 auth_key），其它设备的会话全部吊销
    pub fn online_change_password(&self, new_password: &str) -> Result<Value> {
        check_password(new_password)?;
        self.require_logged_in()?;
        // 先用新密码把 blob 加密传上去，都成功了才换凭证、存新密码
        let marker = pending_marker(&self.ctx);
        let out = upload_current(&self.ctx, &self.sync, true, Some(new_password.trim()))?;
        if let Some(m) = marker {
            let _ = self
                .ctx
                .store
                .clear_kv_if(crate::sync::worker::ONLINE_DIRTY_KEY, &m);
        }
        let salt = random_salt();
        let body = serde_json::to_vec(&json!({
            "salt": salt,
            "kdf_iters": AUTH_ROUNDS,
            "auth_key": derive_auth_key(new_password, &salt, AUTH_ROUNDS),
        }))?;
        let auth = auth_header(&self.ctx)?;
        let base = server_base(&load_state(&self.ctx)?);
        httpc::request(
            "POST",
            &format!("{base}/v1/passwd"),
            &[("Authorization", &auth), ("Content-Type", "application/json")],
            Some(&body),
            OP_TIMEOUT,
        )?
        .error_for_status()?;
        self.ctx.secrets.set(KEY_PASSWORD, new_password.trim())?;
        Ok(out)
    }

    /// 下载服务器上的最新备份恢复到本机。密码缺省用凭据库里存的
    pub fn online_restore(&self, password: Option<&str>) -> Result<super::backup::RestoreReport> {
        let st = self.require_logged_in()?;
        let auth = auth_header(&self.ctx)?;
        let base = server_base(&st);
        let resp = httpc::request("GET", &format!("{base}/v1/backup"), &[("Authorization", &auth)], None, OP_TIMEOUT)?;
        if resp.status == 401 {
            return Err(mark_needs_relogin(&self.ctx));
        }
        let pw = password
            .map(str::to_string)
            .or_else(|| self.ctx.secrets.get(KEY_PASSWORD).ok().flatten())
            .filter(|p| !p.is_empty())
            .ok_or_else(|| Error::config("请输入云端密码"))?;
        let data: BackupData = serde_json::from_slice(&decrypt_backup(&resp.error_for_status()?.body, &pw)?)?;
        self.restore_from_cloud(data)
    }

    /// 删除云端账号。delete_cloud=true 时连服务器上的账号和数据一起删，成功才清本地——
    /// 服务器够不着时不允许静默丢掉远端；这种删除必须带上云端密码做本人校验
    pub fn online_unlink(&self, delete_cloud: bool, password: Option<&str>) -> Result<Value> {
        let st = load_state(&self.ctx)?;
        if delete_cloud && st.enabled && !st.user_id.is_empty() {
            let stored = self
                .ctx
                .secrets
                .get(KEY_PASSWORD)?
                .filter(|s| !s.is_empty())
                .ok_or_else(|| Error::config("云端密码丢失，请重新登录后再删除"))?;
            let typed = password.unwrap_or_default().trim();
            if typed.is_empty() {
                return Err(Error::config("删除云端账号需要输入云端密码确认"));
            }
            if typed != stored {
                return Err(Error::config("云端密码不对"));
            }
            let auth = auth_header(&self.ctx)?;
            let base = server_base(&st);
            let resp = httpc::request("DELETE", &format!("{base}/v1/account"), &[("Authorization", &auth)], None, OP_TIMEOUT)?;
            if resp.status == 401 {
                return Err(mark_needs_relogin(&self.ctx));
            }
            resp.error_for_status()?;
        }
        self.ctx.secrets.delete(KEY_TOKEN)?;
        self.ctx.secrets.delete(KEY_PASSWORD)?;
        // 保留 server：之后想用别的账号，还知道回哪个服务器
        save_state(&self.ctx, &OnlineState { server: st.server.clone(), ..Default::default() })?;
        Ok(json!({ "ok": true }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppPaths;
    use crate::model::{ContactInput};
    use crate::secret::SecretStore;
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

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

    /// 内存假备份服务器：实现注册/登录（参数+登录）/登出/改密码/me/上传/下载/删除/health，
    /// 鉴权就是令牌查表，凭证比对是明文字符串——够验证客户端逻辑，不追求真加密
    struct Fake {
        base: String,
        st: Arc<std::sync::Mutex<FakeState>>,
        stop: Arc<AtomicBool>,
    }

    struct FakeUser {
        username: String,
        salt: String,
        kdf_iters: u32,
        auth_key: String,
        versions: Vec<Vec<u8>>,
        // 版本号单调递增（和真服务器一致，prune 清空也不回退）
        next_version: i64,
    }

    #[derive(Default)]
    struct FakeState {
        invite_required: bool,
        invites: Vec<String>,
        user: Option<FakeUser>,
        tokens: HashMap<String, String>, // token → username
        // 置位后所有令牌鉴权都失败，模拟会话过期
        auth_expired: bool,
        requests: Vec<String>,
        registered: usize,
        idc: u32,
    }

    impl Fake {
        fn start(invite_required: bool) -> Fake {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let st = Arc::new(std::sync::Mutex::new(FakeState { invite_required, ..Default::default() }));
            let stop = Arc::new(AtomicBool::new(false));
            let st2 = Arc::clone(&st);
            let stop2 = Arc::clone(&stop);
            std::thread::spawn(move || {
                while let Ok((stream, _)) = listener.accept() {
                    if stop2.load(Ordering::Relaxed) {
                        break;
                    }
                    handle(stream, &mut st2.lock().unwrap());
                }
            });
            Fake { base, st, stop }
        }

        fn state(&self) -> std::sync::MutexGuard<'_, FakeState> {
            self.st.lock().unwrap()
        }

        fn stop(&self) {
            self.stop.store(true, Ordering::Relaxed);
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            self.stop();
        }
    }

    /// 读一个请求，直接把响应写回去
    fn handle(stream: std::net::TcpStream, st: &mut FakeState) {
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let mut parts = line.trim().split_whitespace();
        let method = parts.next().unwrap_or("").to_string();
        let path = parts.next().unwrap_or("").to_string();
        let (path, query) = match path.split_once('?') {
            Some((p, q)) => (p.to_string(), q.to_string()),
            None => (path.clone(), String::new()),
        };
        let mut content_length = 0usize;
        let mut auth = String::new();
        loop {
            let mut h = String::new();
            if reader.read_line(&mut h).unwrap_or(0) == 0 {
                return;
            }
            let t = h.trim_end();
            if t.is_empty() {
                break;
            }
            let lower = t.to_ascii_lowercase();
            if lower.starts_with("content-length:") {
                content_length = lower[15..].trim().parse().unwrap_or(0);
            }
            if lower.starts_with("authorization:") {
                auth = t[14..].trim().to_string();
            }
        }
        let mut body = vec![0u8; content_length];
        if content_length > 0 {
            if reader.read_exact(&mut body).is_err() {
                return;
            }
        }
        st.requests.push(format!("{method} {path}?{query}"));

        let code: u16;
        let mut payload: Value = Value::Null;
        let mut binary: Option<Vec<u8>> = None;
        match (method.as_str(), path.as_str()) {
            ("POST", "/v1/register") => {
                let p: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let invite = p["invite"].as_str().unwrap_or("").trim().to_string();
                let username = p["username"].as_str().unwrap_or("").trim().to_string();
                if st.invite_required && (invite.is_empty() || !st.invites.contains(&invite)) {
                    code = 422;
                    payload = json!({ "kind": "config", "message": "邀请码不存在或已被使用" });
                } else if username.is_empty()
                    || st.user.as_ref().is_some_and(|u| u.username == username)
                {
                    code = 422;
                    payload = json!({ "kind": "config", "message": "这个用户名已经被注册了" });
                } else {
                    st.registered += 1;
                    st.idc += 1;
                    st.user = Some(FakeUser {
                        username,
                        salt: p["salt"].as_str().unwrap_or("").to_string(),
                        kdf_iters: p["kdf_iters"].as_u64().unwrap_or(0) as u32,
                        auth_key: p["auth_key"].as_str().unwrap_or("").to_string(),
                        versions: Vec::new(),
                        next_version: 0,
                    });
                    let token = format!("token-{}", st.idc);
                    st.tokens.insert(token.clone(), st.user.as_ref().unwrap().username.clone());
                    code = 200;
                    payload = json!({ "token": token, "user_id": "user1", "username": st.user.as_ref().unwrap().username, "max_versions": 5 });
                }
            }
            ("GET", "/v1/login/params") => {
                let name = query.split('&').find_map(|p| p.strip_prefix("username=")).unwrap_or("").to_string();
                match st.user.as_ref().filter(|u| u.username == name) {
                    Some(u) => {
                        code = 200;
                        payload = json!({ "salt": u.salt, "kdf_iters": u.kdf_iters });
                    }
                    None => {
                        code = 404;
                        payload = json!({ "kind": "not_found", "message": "参数缺失" });
                    }
                }
            }
            ("POST", "/v1/login") => {
                let p: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let username = p["username"].as_str().unwrap_or("").trim().to_string();
                let auth_key = p["auth_key"].as_str().unwrap_or("").to_string();
                match st.user.as_ref().filter(|u| u.username == username && u.auth_key == auth_key) {
                    Some(u) => {
                        st.idc += 1;
                        let token = format!("token-{}", st.idc);
                        st.tokens.insert(token.clone(), u.username.clone());
                        code = 200;
                        payload = json!({ "token": token, "user_id": "user1", "username": u.username, "max_versions": 5 });
                    }
                    None => {
                        code = 401;
                        payload = json!({ "kind": "auth", "message": "用户名或密码不对" });
                    }
                }
            }
            ("POST", "/v1/logout") => {
                let token = auth.strip_prefix("Bearer ").unwrap_or("");
                st.tokens.remove(token);
                code = 200;
                payload = json!({ "ok": true });
            }
            ("POST", "/v1/passwd") => {
                let token = auth.strip_prefix("Bearer ").unwrap_or("");
                let name = st.tokens.get(token).cloned();
                let valid = name.is_some() && !st.auth_expired;
                match (valid, st.user.as_mut()) {
                    (true, Some(u)) => {
                        let p: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                        u.salt = p["salt"].as_str().unwrap_or("").to_string();
                        u.kdf_iters = p["kdf_iters"].as_u64().unwrap_or(0) as u32;
                        u.auth_key = p["auth_key"].as_str().unwrap_or("").to_string();
                        // 和真服务器一致：换凭证后吊销其它会话，只留当前这个
                        let cur = token.to_string();
                        st.tokens.retain(|k, _| *k == cur);
                        code = 200;
                        payload = json!({ "ok": true });
                    }
                    _ => {
                        code = 401;
                        payload = json!({ "kind": "auth", "message": "鉴权失败" });
                    }
                }
            }
            ("GET", "/v1/me") => {
                if !auth_ok(st, &auth) {
                    code = 401;
                    payload = json!({ "kind": "auth", "message": "鉴权失败" });
                } else {
                    let u = st.user.as_ref().unwrap();
                    let bytes: i64 = u.versions.iter().map(|v| v.len() as i64).sum();
                    code = 200;
                    payload = json!({ "account_id": "user1", "username": u.username, "versions": u.versions.len(), "latest_version": u.next_version, "used_bytes": bytes, "last_upload_at": 1, "uploads": u.versions.len(), "created_at": 0, "max_versions": 5, "max_blob_bytes": 2097152 });
                }
            }
            ("PUT", "/v1/backup") => {
                if !auth_ok(st, &auth) {
                    code = 401;
                    payload = json!({ "kind": "auth", "message": "鉴权失败" });
                } else if body.len() < 10 || &body[..10] != b"MAILHUBBK1" {
                    code = 422;
                    payload = json!({ "kind": "config", "message": "这不是 MailHub 的备份文件" });
                } else {
                    let u = st.user.as_mut().unwrap();
                    let latest = u.next_version;
                    // 和真服务器一样执行基线校验：基线落后就 409
                    let stale = query
                        .split('&')
                        .find_map(|p| p.strip_prefix("base="))
                        .map(|b| b.parse::<i64>().unwrap_or(-1) != latest)
                        .unwrap_or(false);
                    if stale {
                        code = 409;
                        payload = json!({ "kind": "conflict", "message": "服务器上有更新的备份版本" });
                    } else {
                        if query.contains("prune=1") {
                            u.versions.clear();
                        }
                        u.next_version += 1;
                        u.versions.push(body.clone());
                        code = 200;
                        payload = json!({ "version": u.next_version, "size": body.len(), "max_versions": 5 });
                    }
                }
            }
            ("GET", "/v1/backup") => {
                if !auth_ok(st, &auth) {
                    code = 401;
                    payload = json!({ "kind": "auth", "message": "鉴权失败" });
                } else if let Some(v) = st.user.as_ref().and_then(|u| u.versions.last()) {
                    code = 200;
                    binary = Some(v.clone());
                } else {
                    code = 404;
                    payload = json!({ "kind": "not_found", "message": "还没有备份" });
                }
            }
            ("DELETE", "/v1/account") => {
                if !auth_ok(st, &auth) {
                    code = 401;
                    payload = json!({ "kind": "auth", "message": "鉴权失败" });
                } else {
                    st.user = None;
                    st.tokens.clear();
                    code = 200;
                    payload = json!({ "ok": true });
                }
            }
            ("GET", "/health") => {
                code = 200;
                payload = json!({ "ok": true, "version": "0.1.0", "invite_required": st.invite_required, "accounts": 1, "bytes": 0, "uptime_secs": 1 });
            }
            _ => {
                code = 404;
                payload = json!({ "kind": "not_found", "message": "没有这个接口" });
            }
        }
        let out = match binary {
            Some(data) => format!("HTTP/1.1 {code} T\r\nConnection: close\r\nContent-Type: application/octet-stream\r\nx-backup-version: {}\r\nContent-Length: {}\r\n\r\n", st.user.as_ref().map_or(0, |u| u.versions.len()), data.len()).into_bytes().into_iter().chain(data).collect::<Vec<u8>>(),
            None => {
                let text = payload.to_string();
                format!("HTTP/1.1 {code} T\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{text}", text.len()).into_bytes()
            }
        };
        let mut sock = reader.into_inner();
        let _ = sock.write_all(&out);
    }

    fn auth_ok(st: &FakeState, auth: &str) -> bool {
        if st.auth_expired {
            return false;
        }
        let token = auth.strip_prefix("Bearer ").unwrap_or("");
        match st.user.as_ref() {
            Some(u) => st.tokens.get(token).is_some_and(|name| *name == u.username),
            None => false,
        }
    }

    fn seed_server_url(service: &Service, url: &str) {
        let st = OnlineState { server: url.to_string(), ..Default::default() };
        service.ctx.store.set_kv(KV_STATE, &serde_json::to_string(&st).unwrap()).unwrap();
    }

    fn add_contact(service: &Service, email: &str, name: &str) {
        // 走 Service 的保存入口，这样脏标记和真实使用路径一致
        service
            .save_contact(&ContactInput { email: email.into(), name: name.into(), ..Default::default() })
            .unwrap();
    }

    #[test]
    fn register_login_upload_restore_roundtrip() {
        let (service, _tmp) = service();
        let fake = Fake::start(false);
        seed_server_url(&service, &fake.base);
        add_contact(&service, "x@qq.com", "小徐");
        service
            .save_account(&crate::model::AccountInput {
                email: "a@163.com".into(),
                auth_code: Some("code-a".into()),
                ..Default::default()
            })
            .unwrap();

        // 注册：令牌和密码进凭据库，状态里 enabled + 用户名齐全
        let out = service.online_register("alice", "password123", None).unwrap();
        assert_eq!(out["username"], json!("alice"));
        assert!(service.ctx.secrets.get(KEY_TOKEN).unwrap().unwrap().starts_with("token-"));
        assert!(service.ctx.secrets.get(KEY_PASSWORD).unwrap().unwrap() == "password123");
        let st = load_state(&service.ctx).unwrap();
        assert!(st.enabled && st.username == "alice" && !st.user_id.is_empty());
        assert_eq!(st.server, fake.base);
        // 注册后立刻传了第一份
        assert_eq!(out["upload"]["version"], json!(1));
        assert_eq!(fake.state().user.as_ref().unwrap().versions.len(), 1);
        // 服务器收到的是密文 + 正确的鉴权头
        assert_eq!(fake.state().user.as_ref().unwrap().versions[0][..10], b"MAILHUBBK1"[..]);
        let reqs = fake.state().requests.clone();
        assert!(reqs.iter().any(|r| r.starts_with("PUT /v1/backup?")));

        // 再传一份（手动）
        let v2 = service.online_upload().unwrap();
        assert_eq!(v2["version"], json!(2));

        // 用存好的密码恢复：联系人/账号都还在，没有重复
        let report = service.online_restore(None).unwrap();
        assert_eq!(report.accounts, 1);
        assert_eq!(report.contacts_kept, 1);
        assert_eq!(report.contacts_new, 0);
        assert_eq!(service.ctx.store.list_accounts().unwrap().len(), 1);

        // 改密码：走 prune，服务器只剩新密码加密的版本；旧密码既恢复不了也登录不了
        let v3 = service.online_change_password("newpass99").unwrap();
        assert_eq!(v3["version"], json!(3));
        assert_eq!(fake.state().user.as_ref().unwrap().versions.len(), 1);
        service.online_restore(Some("newpass99")).unwrap();
        assert!(service.online_restore(Some("password123")).is_err());
        let wrong = service.online_login("alice", "password123");
        assert!(wrong.is_err());
        // 改密码后用新密码登录（重新登录路径）
        service.online_login("alice", "newpass99").unwrap();
        let st = load_state(&service.ctx).unwrap();
        // 同一账号重新登录：同步进度保留
        assert_eq!(st.last_version, 3);

        // 状态：enabled + logged_in + 服务器可达
        let status = service.online_status(true).unwrap();
        assert_eq!(status["enabled"], json!(true));
        assert_eq!(status["logged_in"], json!(true));
        assert_eq!(status["reachable"], json!(true));
        assert_eq!(status["username"], json!("alice"));

        // 登出：令牌吊销，之后上传要重新登录；云端账号和数据不动
        service.online_logout().unwrap();
        assert!(service.ctx.secrets.get(KEY_TOKEN).unwrap().is_none());
        let st = load_state(&service.ctx).unwrap();
        assert!(!st.enabled && st.username == "alice");
        assert!(service.online_upload().is_err());
        assert_eq!(fake.state().user.as_ref().unwrap().versions.len(), 1);
    }

    #[test]
    fn register_and_login_validation() {
        let (service, _tmp) = service();
        let fake = Fake::start(true);
        seed_server_url(&service, &fake.base);
        // 用户名/密码先在本地就拦下，不打服务器
        assert!(service.online_register("a", "password123", None).is_err()); // 用户名太短
        assert!(service.online_register("有中文", "password123", None).is_err()); // 非法字符
        assert!(service.online_register("alice", "pw", None).is_err()); // 密码太短
        assert!(service.online_register("alice", "password123", None).is_err()); // 没带邀请码
        fake.state().invites.push("WELCOME".into());
        service.online_register("alice", "password123", Some("WELCOME")).unwrap();
        // 同名再注册被拒
        assert!(service.online_register("alice", "password123", Some("WELCOME")).is_err());

        // 登录：密码错 → 401；用户名不存在 → 提示去注册，不把防枚举的原文漏出来
        assert!(service.online_login("alice", "wrong-pass").is_err());
        let not_registered = service.online_login("nobody", "password123").unwrap_err();
        assert!(not_registered.to_string().contains("还没注册"));
        assert!(service.online_login("alice", "password123").is_ok());
    }

    /// 两台电脑登录同一账号：谁都不会用旧数据盖掉新数据，
    /// 各自上传时先把云端最新版合并进来，最终两边收敛到同一份内容
    #[test]
    fn two_devices_merge_instead_of_overwrite() {
        let (a, _ta) = service();
        let (b, _tb) = service();
        let fake = Fake::start(false);
        seed_server_url(&a, &fake.base);
        seed_server_url(&b, &fake.base);

        // 电脑 A：联系人甲，注册后自动上传 v1
        add_contact(&a, "x-from-a@qq.com", "甲");
        a.online_register("alice", "password123", None).unwrap();
        assert_eq!(fake.state().user.as_ref().unwrap().next_version, 1);

        // 电脑 B：同一账号登录（last_version=0，没消化过云端内容），只有联系人乙
        b.online_login("alice", "password123").unwrap();
        add_contact(&b, "y-from-b@qq.com", "乙");
        // B 上传：发现云端 v1 自己没见过 → 先合并（甲进 B 的本地库）→ 推出 v2 = 甲∪乙
        let v2 = b.online_upload().unwrap();
        assert_eq!(v2["version"], json!(2));
        assert!(b.ctx.store.contact_by_email("x-from-a@qq.com").unwrap().is_some());
        // 云端 v2 的密文里两个联系人都在
        {
            let st = fake.state();
            let data: Value = serde_json::from_slice(&decrypt_backup(&st.user.as_ref().unwrap().versions[1], "password123").unwrap()).unwrap();
            let emails: Vec<&str> = data["contacts"].as_array().unwrap().iter().map(|c| c["email"].as_str().unwrap()).collect();
            assert!(emails.contains(&"x-from-a@qq.com") && emails.contains(&"y-from-b@qq.com"));
        }

        // 电脑 A 带着旧认知（只见过 v1）上线并上传：不许盖掉 B 的 v2，
        // 先把 v2 合并进 A（乙进 A 的本地库）→ 推出 v3，两边数据完全收敛
        a.online_upload().unwrap();
        assert!(a.ctx.store.contact_by_email("y-from-b@qq.com").unwrap().is_some());
        assert_eq!(fake.state().user.as_ref().unwrap().next_version, 3);
        {
            let st = fake.state();
            let data: Value = serde_json::from_slice(&decrypt_backup(&st.user.as_ref().unwrap().versions[2], "password123").unwrap()).unwrap();
            let emails: Vec<&str> = data["contacts"].as_array().unwrap().iter().map(|c| c["email"].as_str().unwrap()).collect();
            assert!(emails.contains(&"x-from-a@qq.com") && emails.contains(&"y-from-b@qq.com"));
        }
        // B 也追平（把 v3 合并进本地），之后任意一端再传都不会再有新内容差异
        b.online_upload().unwrap();
        assert!(b.ctx.store.list_accounts().unwrap().len() == a.ctx.store.list_accounts().unwrap().len());
    }

    /// 会话失效：上传碰到 401 就置 needs_relogin，不再空转；重新登录后恢复
    #[test]
    fn session_expiry_sets_needs_relogin() {
        let (service, _tmp) = service();
        let fake = Fake::start(false);
        seed_server_url(&service, &fake.base);
        add_contact(&service, "x@qq.com", "小徐");
        service.online_register("alice", "password123", None).unwrap();

        fake.state().auth_expired = true;
        let err = service.online_upload().unwrap_err().to_string();
        assert!(err.contains("重新登录"), "错误要提示重新登录：{err}");
        let st = load_state(&service.ctx).unwrap();
        assert!(st.needs_relogin);

        // 重新登录（同一账号）：needs_relogin 清掉，进度保留，上传恢复
        service.online_login("alice", "password123").unwrap();
        let st = load_state(&service.ctx).unwrap();
        assert!(!st.needs_relogin);
        assert_eq!(st.last_version, 1);
        fake.state().auth_expired = false;
        service.online_upload().unwrap();
    }

    /// 旧版「备份 ID + 恢复密钥」绑定：新协议下等价于未登录，旧秘密清掉、
    /// 服务器地址保留
    #[test]
    fn legacy_binding_is_reset() {
        let (service, _tmp) = service();
        let old = json!({
            "enabled": true,
            "server": "https://backup.example.com",
            "account_id": "slot0001",
            "registered_at": 123456,
            "last_version": 7,
        });
        service.ctx.store.set_kv(KV_STATE, &old.to_string()).unwrap();
        service.ctx.secrets.set(LEGACY_KEY_RECOVERY, "rk-123").unwrap();
        service.ctx.secrets.set(LEGACY_KEY_PASSWORD, "old-pass").unwrap();

        let status = service.online_status(false).unwrap();
        assert_eq!(status["enabled"], json!(false));
        assert_eq!(status["server"], json!("https://backup.example.com"));
        assert!(service.ctx.secrets.get(LEGACY_KEY_RECOVERY).unwrap().is_none());
        assert!(service.ctx.secrets.get(LEGACY_KEY_PASSWORD).unwrap().is_none());
        assert!(service.online_upload().is_err());
    }

    #[test]
    fn operations_require_login() {
        let (service, _tmp) = service();
        assert!(service.online_upload().is_err());
        assert!(service.online_restore(Some("whatever1")).is_err());
        let status = service.online_status(true).unwrap();
        assert_eq!(status["enabled"], json!(false));
        assert_eq!(status["logged_in"], json!(false));
    }

    #[test]
    fn dirty_marks_on_changes() {
        let (service, _tmp) = service();
        add_contact(&service, "z@qq.com", "小赵");
        assert!(service.online.is_dirty());
        service.ctx.online_dirty.store(false, Ordering::Relaxed);
        service
            .save_account(&crate::model::AccountInput { email: "b@163.com".into(), auth_code: Some("x".into()), ..Default::default() })
            .unwrap();
        assert!(service.online.is_dirty());
    }

    #[test]
    fn dirty_marker_is_persisted_and_cleared_conditionally() {
        let (service, _tmp) = service();
        service.ctx.online_dirty.store(false, Ordering::SeqCst);
        let _ = service
            .ctx
            .store
            .clear_kv_if(crate::sync::worker::ONLINE_DIRTY_KEY, "x");
        // 清掉测试初始可能存在的标记，再走真实保存入口
        if let Ok(Some(old)) = service
            .ctx
            .store
            .get_kv(crate::sync::worker::ONLINE_DIRTY_KEY)
        {
            service
                .ctx
                .store
                .clear_kv_if(crate::sync::worker::ONLINE_DIRTY_KEY, &old)
                .unwrap();
        }
        add_contact(&service, "first@qq.com", "甲");
        assert!(service.online.is_dirty());
        let first = pending_marker(&service.ctx).expect("改动后要落持久标记");
        assert_eq!(
            service.ctx.store.get_kv(crate::sync::worker::ONLINE_DIRTY_KEY).unwrap(),
            Some(first.clone())
        );
        // 模拟上传开始时的内存复位，再发生新改动：标记要换成新的
        service.ctx.online_dirty.store(false, Ordering::SeqCst);
        add_contact(&service, "second@qq.com", "乙");
        let second = pending_marker(&service.ctx).unwrap();
        assert_ne!(first, second);
        // 旧标记不能清掉新标记；新标记清完才算干净
        assert!(!service
            .ctx
            .store
            .clear_kv_if(crate::sync::worker::ONLINE_DIRTY_KEY, &first)
            .unwrap());
        assert_eq!(pending_marker(&service.ctx), Some(second.clone()));
        assert!(service
            .ctx
            .store
            .clear_kv_if(crate::sync::worker::ONLINE_DIRTY_KEY, &second)
            .unwrap());
        assert_eq!(pending_marker(&service.ctx), None);
    }

    #[test]
    fn manual_upload_clears_pending_marker() {
        let (service, _tmp) = service();
        let fake = Fake::start(false);
        seed_server_url(&service, &fake.base);
        add_contact(&service, "m@qq.com", "小马");
        service.online_register("alice", "password123", None).unwrap();
        // 注册上传后：标记已清，再改动再手动上传也会清
        assert_eq!(pending_marker(&service.ctx), None);
        add_contact(&service, "n@qq.com", "小牛");
        assert!(pending_marker(&service.ctx).is_some());
        service.online_upload().unwrap();
        assert_eq!(pending_marker(&service.ctx), None);
    }

    #[test]
    fn startup_worker_uploads_persisted_pending_change() {
        let (service, _tmp) = service();
        let fake = Fake::start(false);
        seed_server_url(&service, &fake.base);
        add_contact(&service, "a@qq.com", "小甲");
        service.online_register("alice", "password123", None).unwrap();
        assert_eq!(fake.state().user.as_ref().unwrap().next_version, 1);
        // 模拟退出前又改了数据但没来得及上传：只有持久标记留在库里
        add_contact(&service, "b@qq.com", "小乙");
        assert!(pending_marker(&service.ctx).is_some());
        let worker = OnlineWorker::spawn(Arc::clone(&service.ctx), Arc::clone(&service.sync));
        for _ in 0..60 {
            if fake.state().user.as_ref().unwrap().next_version >= 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(fake.state().user.as_ref().unwrap().next_version, 2);
        assert_eq!(pending_marker(&service.ctx), None);
        worker.stop();
    }
}
