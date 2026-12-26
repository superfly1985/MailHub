//! 在线备份客户端：把备份密文传到自己的备份服务器（mailhub-backupd）。
//! 零知识：服务器只存密文和恢复密钥的哈希，两个本地秘密都在系统凭据库里——
//! 恢复密钥（服务器上的身份凭据）、备份密码（加密用，从不上传）。
//!
//! 账号、通讯录、偏好变动后由 OnlineWorker 防抖上传；换电脑用「备份 ID +
//! 恢复密钥 + 备份密码」三件套在新机上绑定并恢复。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::db;
use crate::error::{Error, Result};
use crate::httpc;
use crate::sync::Ctx;

use super::backup::{decrypt_backup, encrypt_backup, restore_backup_data, BackupData};
use super::{Service, SyncManager};

/// 自建备份服务的默认地址；MAILHUB_BACKUP_URL 可以整个换掉（自托管/测试）
const DEFAULT_SERVER: &str = "https://mailhub-backup.meta-qa.cn";
const KEY_RECOVERY: &str = "online:recovery_key";
const KEY_PASSWORD: &str = "online:password";
/// settings 表里存绑定状态的 key
const KV_STATE: &str = "online";
/// 与服务器约定的密文上限一致（mailhub-backupd 的 MAX_BLOB）
const MAX_BLOB: usize = 2 * 1024 * 1024;
/// 上传/下载等大动作的读超时；状态探测要短，别让界面等
const OP_TIMEOUT: Duration = Duration::from_secs(30);
const PING_TIMEOUT: Duration = Duration::from_secs(6);
/// 自动上传的防抖窗口：worker 每 60 秒看一次脏标记
const WORKER_TICK: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OnlineState {
    #[serde(default)]
    pub enabled: bool,
    /// 实际在用的服务地址（注册/绑定时定下来，之后不再漂移）
    #[serde(default)]
    pub server: String,
    #[serde(default)]
    pub account_id: String,
    #[serde(default)]
    pub registered_at: i64,
    #[serde(default)]
    pub last_upload_at: i64,
    #[serde(default)]
    pub last_version: i64,
    #[serde(default)]
    pub last_bytes: i64,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub fail_count: u32,
}

pub(crate) fn load_state(ctx: &Ctx) -> Result<OnlineState> {
    let raw = ctx.store.get_kv(KV_STATE)?;
    Ok(raw.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default())
}

pub(crate) fn save_state(ctx: &Ctx, st: &OnlineState) -> Result<()> {
    ctx.store.set_kv(KV_STATE, &serde_json::to_string(st)?)
}

fn server_base(st: &OnlineState) -> String {
    if !st.server.trim().is_empty() {
        return st.server.trim().trim_end_matches('/').to_string();
    }
    std::env::var("MAILHUB_BACKUP_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .unwrap_or_else(|| DEFAULT_SERVER.to_string())
}

fn recovery_key(ctx: &Ctx) -> Result<String> {
    ctx.secrets
        .get(KEY_RECOVERY)?
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::config("恢复密钥丢失，请在设置里重新登录在线备份"))
}

fn auth_header(ctx: &Ctx, st: &OnlineState) -> Result<String> {
    Ok(format!("Bearer {}:{}", st.account_id, recovery_key(ctx)?))
}

fn check_password(password: &str) -> Result<()> {
    if password.trim().chars().count() < 6 {
        return Err(Error::config("备份密码至少 6 位，太短保护不住授权码"));
    }
    Ok(())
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
/// 多台电脑共用一个槽位：上传带基线版本（我见过的最新版），服务器发现基线
/// 落后就回 409；这时先拉云端最新版合并进本地（账号按邮箱归并、通讯录并集），
/// 让这份快照把两边的数据都带上再推。判定看服务器的版本号，不看各机器的时钟。
fn upload_current(ctx: &Ctx, sync: &SyncManager, prune: bool, password_override: Option<&str>) -> Result<Value> {
    let st = load_state(ctx)?;
    if !st.enabled || st.account_id.is_empty() {
        return Err(Error::config("还没有开启在线备份"));
    }
    let base = server_base(&st);
    let auth = auth_header(ctx, &st)?;
    let stored_password = ctx
        .secrets
        .get(KEY_PASSWORD)?
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::config("备份密码丢失，请重新设置在线备份"))?;
    let encrypt_password = password_override.unwrap_or(&stored_password);

    let mut seen = st.last_version.max(0);
    for _ in 0..3 {
        // 云端有本地没见过的版本：先合并（解密用存好的旧密码——改密码场景下
        // 云端旧版本正是旧密码加密的）。快照必须在合并之后再收集，
        // 这样推上去的内容才带着两边的最新数据，不会把云端顶掉
        let latest = latest_version(&base, &auth)?;
        if latest > seen {
            merge_latest(ctx, sync, &base, &auth, &stored_password)?;
            seen = latest;
        }
        let (data, _) = super::backup::collect_backup_data(ctx)?;
        let plain = serde_json::to_vec(&data)?;
        if plain.len() > MAX_BLOB {
            return Err(Error::general("备份内容超过 2MB 上限，先清理一下不需要的账号"));
        }
        let blob = encrypt_backup(&plain, encrypt_password)?;
        let url = if prune { format!("{base}/v1/backup?base={seen}&prune=1") } else { format!("{base}/v1/backup?base={seen}") };
        let resp = httpc::request(
            "PUT",
            &url,
            &[("Authorization", &auth), ("Content-Type", "application/octet-stream")],
            Some(&blob),
            OP_TIMEOUT,
        )?;
        if resp.status == 409 {
            // 查完最新版到推送之间又有人传了：重新对齐基线再来一轮
            seen = latest_version(&base, &auth)?;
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
fn latest_version(base: &str, auth: &str) -> Result<i64> {
    let resp = httpc::request("GET", &format!("{base}/v1/me"), &[("Authorization", auth)], None, OP_TIMEOUT)?
        .error_for_status()?;
    let v: Value = serde_json::from_slice(&resp.body)?;
    Ok(v["latest_version"].as_i64().unwrap_or(0))
}

/// 拉云端最新备份并合并进本地数据库
fn merge_latest(ctx: &Ctx, sync: &SyncManager, base: &str, auth: &str, password: &str) -> Result<()> {
    let resp =
        httpc::request("GET", &format!("{base}/v1/backup"), &[("Authorization", auth)], None, OP_TIMEOUT)?
            .error_for_status()?;
    let data: BackupData = serde_json::from_slice(&decrypt_backup(&resp.body, password)?)?;
    restore_backup_data(ctx, sync, data)?;
    Ok(())
}

/// 账号/通讯录/偏好变过之后由各改动点调一下；worker 会挑空上传
pub struct OnlineWorker {
    ctx: Arc<Ctx>,
    sync: Arc<SyncManager>,
    dirty: AtomicBool,
    stop: AtomicBool,
}

impl OnlineWorker {
    pub fn spawn(ctx: Arc<Ctx>, sync: Arc<SyncManager>) -> Arc<Self> {
        let w = Arc::new(Self { ctx, sync, dirty: AtomicBool::new(false), stop: AtomicBool::new(false) });
        let w2 = Arc::clone(&w);
        let _ = std::thread::Builder::new().name("online-backup".into()).spawn(move || w2.run());
        w
    }

    pub(crate) fn mark_dirty(&self) {
        self.dirty.store(true, Ordering::Relaxed);
    }

    #[cfg(test)]
    pub(crate) fn is_dirty(&self) -> bool {
        self.dirty.load(Ordering::Relaxed)
    }

    pub(crate) fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    fn run(&self) {
        // 一秒一粒度地睡，停机指令不用等满一分钟
        let ticks = (WORKER_TICK.as_secs() as u32).max(1);
        loop {
            for _ in 0..ticks {
                if self.stop.load(Ordering::Relaxed) {
                    return;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
            if !self.dirty.swap(false, Ordering::Relaxed) {
                continue;
            }
            let st = match load_state(&self.ctx) {
                Ok(s) => s,
                Err(_) => continue,
            };
            if !st.enabled || st.account_id.is_empty() {
                continue;
            }
            match upload_current(&self.ctx, &self.sync, false, None) {
                Ok(_) => {}
                Err(e) => {
                    // 失败：记下次数和原因给界面提示，保持脏标记下个周期接着试
                    if let Ok(mut st) = load_state(&self.ctx) {
                        st.fail_count += 1;
                        st.last_error = Some(e.to_string());
                        let _ = save_state(&self.ctx, &st);
                    }
                    self.dirty.store(true, Ordering::Relaxed);
                }
            }
        }
    }
}

impl Service {
    pub(crate) fn mark_online_dirty(&self) {
        self.online.mark_dirty();
    }

    fn require_enabled(&self) -> Result<OnlineState> {
        let st = load_state(&self.ctx)?;
        if !st.enabled || st.account_id.is_empty() {
            return Err(Error::config("还没有开启在线备份"));
        }
        Ok(st)
    }

    /// 本地状态 +（可选）服务器探测。界面轮询这个接口画状态卡和失败提示
    pub fn online_status(&self, ping: bool) -> Result<Value> {
        let st = load_state(&self.ctx)?;
        let base = server_base(&st);
        let mut v = json!({
            "enabled": st.enabled,
            "server": base,
            "account_id": st.account_id,
            "registered_at": st.registered_at,
            "last_upload_at": st.last_upload_at,
            "last_version": st.last_version,
            "last_bytes": st.last_bytes,
            "last_error": st.last_error,
            "fail_count": st.fail_count,
            "has_password": matches!(self.ctx.secrets.get(KEY_PASSWORD), Ok(Some(p)) if !p.is_empty()),
            "has_recovery": matches!(self.ctx.secrets.get(KEY_RECOVERY), Ok(Some(p)) if !p.is_empty()),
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

    /// 注册一个备份槽位并立刻上传第一份。恢复密钥只在这时出现一次，交给界面展示
    pub fn online_register(&self, invite: Option<&str>, password: &str) -> Result<Value> {
        check_password(password)?;
        let base = server_base(&load_state(&self.ctx)?);
        let body = serde_json::to_vec(&json!({ "invite": invite.unwrap_or("") }))?;
        let resp = httpc::request(
            "POST",
            &format!("{base}/v1/register"),
            &[("Content-Type", "application/json")],
            Some(&body),
            OP_TIMEOUT,
        )?
        .error_for_status()?;
        let v: Value = serde_json::from_slice(&resp.body)?;
        let account_id = v["account_id"].as_str().unwrap_or_default().to_string();
        let recovery = v["recovery_key"].as_str().unwrap_or_default().to_string();
        if account_id.is_empty() || recovery.is_empty() {
            return Err(Error::protocol("服务器返回的注册结果不完整"));
        }
        self.ctx.secrets.set(KEY_RECOVERY, &recovery)?;
        self.ctx.secrets.set(KEY_PASSWORD, password.trim())?;
        save_state(
            &self.ctx,
            &OnlineState {
                enabled: true,
                server: base,
                account_id: account_id.clone(),
                registered_at: db::now(),
                ..Default::default()
            },
        )?;
        // 第一份立刻传；失败不推翻注册（状态里能看到 last_error）
        let upload = upload_current(&self.ctx, &self.sync, false, None).map(|v| json!({ "version": v["version"], "size": v["size"] })).unwrap_or_else(|e| json!({ "error": e.to_string() }));
        Ok(json!({
            "account_id": account_id,
            "recovery_key": recovery,
            "max_versions": v["max_versions"],
            "upload": upload,
        }))
    }

    /// 在新电脑上用三件套绑定已有备份。恢复密钥当场验证，密码则用服务器上的
    /// 最新备份试解一次——存进去之前确认它真的解得开
    pub fn online_bind(&self, account_id: &str, recovery_key: &str, password: &str) -> Result<Value> {
        let base = server_base(&load_state(&self.ctx)?);
        let auth = format!("Bearer {}:{}", account_id.trim(), recovery_key.trim());
        let resp = httpc::request("GET", &format!("{base}/v1/me"), &[("Authorization", &auth)], None, OP_TIMEOUT)?
            .error_for_status()?;
        let me: Value = serde_json::from_slice(&resp.body)?;
        // 服务器上有历史备份就必须能解开，否则存了个错密码，将来恢复时才发现就晚了
        if me["versions"].as_i64().unwrap_or(0) > 0 {
            let dl = httpc::request("GET", &format!("{base}/v1/backup"), &[("Authorization", &auth)], None, OP_TIMEOUT)?
                .error_for_status()?;
            decrypt_backup(&dl.body, password).map_err(|_| Error::config("备份密码不对，解不开服务器上的备份"))?;
        }
        self.ctx.secrets.set(KEY_RECOVERY, recovery_key.trim())?;
        self.ctx.secrets.set(KEY_PASSWORD, password.trim())?;
        save_state(
            &self.ctx,
            &OnlineState {
                enabled: true,
                server: base,
                account_id: account_id.trim().to_string(),
                registered_at: db::now(),
                // last_version 记的是「内容已经合并进本机的版本」。绑定方还没消化过
                // 云端任何版本，记 0：第一次上传会先拉云端合并，不会把云端旧数据顶掉
                last_version: 0,
                ..Default::default()
            },
        )?;
        Ok(me)
    }

    /// 手动触发一次上传
    pub fn online_upload(&self) -> Result<Value> {
        upload_current(&self.ctx, &self.sync, false, None)
    }

    /// 恢复密钥：换电脑绑定时要用。平时界面上也能回看（它只在注册响应里
    /// 「免费」出现一次，之后就得从这里取）
    pub fn online_recovery_key(&self) -> Result<Value> {
        let st = self.require_enabled()?;
        Ok(json!({
            "account_id": st.account_id,
            "recovery_key": recovery_key(&self.ctx)?,
            "server": server_base(&st),
        }))
    }

    /// 用新密码重加密当前数据并上传，?prune=1 让服务器清掉旧密码加密的历史版本
    pub fn online_change_password(&self, new_password: &str) -> Result<Value> {
        check_password(new_password)?;
        self.require_enabled()?;
        // 先用新密码把 blob 加密传上去，都成功了才把新密码存进凭据库
        let out = upload_current(&self.ctx, &self.sync, true, Some(new_password.trim()))?;
        self.ctx.secrets.set(KEY_PASSWORD, new_password.trim())?;
        Ok(out)
    }

    /// 下载服务器上的最新备份恢复到本机。密码缺省用凭据库里存的
    pub fn online_restore(&self, password: Option<&str>) -> Result<super::backup::RestoreReport> {
        let st = self.require_enabled()?;
        let auth = auth_header(&self.ctx, &st)?;
        let base = server_base(&st);
        let resp = httpc::request("GET", &format!("{base}/v1/backup"), &[("Authorization", &auth)], None, OP_TIMEOUT)?
            .error_for_status()?;
        let pw = password
            .map(str::to_string)
            .or_else(|| self.ctx.secrets.get(KEY_PASSWORD).ok().flatten())
            .filter(|p| !p.is_empty())
            .ok_or_else(|| Error::config("请输入备份密码"))?;
        let data: BackupData = serde_json::from_slice(&decrypt_backup(&resp.body, &pw)?)?;
        self.restore_from_cloud(data)
    }

    /// 解绑。wipe_server=true 时先清掉服务器上的全部数据，成功才清本地——
    /// 服务器够不着时不允许静默丢掉远端
    pub fn online_unlink(&self, wipe_server: bool) -> Result<Value> {
        let st = load_state(&self.ctx)?;
        if wipe_server && st.enabled && !st.account_id.is_empty() {
            let auth = auth_header(&self.ctx, &st)?;
            let base = server_base(&st);
            httpc::request("DELETE", &format!("{base}/v1/account"), &[("Authorization", &auth)], None, OP_TIMEOUT)?
                .error_for_status()?;
        }
        self.ctx.secrets.delete(KEY_RECOVERY)?;
        self.ctx.secrets.delete(KEY_PASSWORD)?;
        // 保留 server：解绑后想重新登录，还知道回哪个服务器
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

    /// 内存假备份服务器：实现 register/me/upload/download/delete/health，
    /// 鉴权就是字符串比对，够验证客户端逻辑
    struct Fake {
        base: String,
        st: Arc<std::sync::Mutex<FakeState>>,
        stop: Arc<AtomicBool>,
    }

    #[derive(Default)]
    struct FakeState {
        invite_required: bool,
        invites: Vec<String>,
        id: Option<String>,
        key: Option<String>,
        versions: Vec<Vec<u8>>,
        // 版本号单调递增（和真服务器一致，prune 清空也不回退）
        next_version: i64,
        requests: Vec<String>,
        registered: usize,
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
                let mut idc = 0u32;
                while let Ok((stream, _)) = listener.accept() {
                    if stop2.load(Ordering::Relaxed) {
                        break;
                    }
                    idc += 1;
                    handle(stream, &mut st2.lock().unwrap(), idc);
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
    fn handle(stream: std::net::TcpStream, st: &mut FakeState, idc: u32) {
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
                let invite: Option<String> = serde_json::from_slice::<Value>(&body)
                    .ok()
                    .and_then(|v| v.get("invite").and_then(Value::as_str).map(str::to_string))
                    .filter(|s| !s.trim().is_empty());
                if st.invite_required && invite.as_deref().map(|c| st.invites.contains(&c.to_string())) != Some(true) {
                    code = 422;
                    payload = json!({ "kind": "config", "message": "邀请码不存在或已被使用" });
                } else {
                    st.registered += 1;
                    let id = format!("slot{idc:012}");
                    let key = format!("recovery-key-{idc}");
                    st.id = Some(id.clone());
                    st.key = Some(key.clone());
                    code = 200;
                    payload = json!({ "account_id": id, "recovery_key": key, "max_versions": 5 });
                }
            }
            ("GET", "/v1/me") => {
                if !auth_ok(st, &auth) {
                    code = 401;
                    payload = json!({ "kind": "auth", "message": "鉴权失败" });
                } else {
                    let bytes: i64 = st.versions.iter().map(|v| v.len() as i64).sum();
                    code = 200;
                    payload = json!({ "account_id": st.id, "versions": st.versions.len(), "latest_version": st.next_version, "used_bytes": bytes, "last_upload_at": 1, "uploads": st.versions.len(), "created_at": 0, "max_versions": 5, "max_blob_bytes": 2097152 });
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
                    let latest = st.next_version;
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
                            st.versions.clear();
                        }
                        st.next_version += 1;
                        st.versions.push(body.clone());
                        code = 200;
                        payload = json!({ "version": st.next_version, "size": body.len(), "max_versions": 5 });
                    }
                }
            }
            ("GET", "/v1/backup") => {
                if !auth_ok(st, &auth) {
                    code = 401;
                    payload = json!({ "kind": "auth", "message": "鉴权失败" });
                } else if let Some(v) = st.versions.last() {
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
                    st.versions.clear();
                    st.id = None;
                    st.key = None;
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
            Some(data) => format!("HTTP/1.1 {code} T\r\nConnection: close\r\nContent-Type: application/octet-stream\r\nx-backup-version: {}\r\nContent-Length: {}\r\n\r\n", st.versions.len(), data.len()).into_bytes().into_iter().chain(data).collect::<Vec<u8>>(),
            None => {
                let text = payload.to_string();
                format!("HTTP/1.1 {code} T\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{text}", text.len()).into_bytes()
            }
        };
        let mut sock = reader.into_inner();
        let _ = sock.write_all(&out);
    }

    fn auth_ok(st: &FakeState, auth: &str) -> bool {
        match (&st.id, &st.key) {
            (Some(id), Some(key)) => auth == format!("Bearer {id}:{key}"),
            _ => false,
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
    fn register_upload_restore_roundtrip() {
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

        // 注册：返回恢复密钥，密钥和密码进凭据库，状态里 enabled=true
        let out = service.online_register(None, "password123").unwrap();
        assert!(out["recovery_key"].as_str().unwrap().starts_with("recovery-key-"));
        assert_eq!(service.ctx.secrets.get(KEY_RECOVERY).unwrap().unwrap(), out["recovery_key"]);
        assert!(service.ctx.secrets.get(KEY_PASSWORD).unwrap().unwrap() == "password123");
        let st = load_state(&service.ctx).unwrap();
        assert!(st.enabled && !st.account_id.is_empty());
        assert_eq!(st.server, fake.base);
        // 注册后立刻传了第一份
        assert_eq!(out["upload"]["version"], json!(1));
        assert_eq!(fake.state().versions.len(), 1);
        // 服务器收到的是密文 + 正确的鉴权头
        assert_eq!(fake.state().versions[0][..10], b"MAILHUBBK1"[..]);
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

        // 改密码：走 prune，服务器只剩新密码加密的版本（版本号仍单调递增）
        let v3 = service.online_change_password("newpass99").unwrap();
        assert_eq!(v3["version"], json!(3));
        assert_eq!(fake.state().versions.len(), 1);
        service.online_restore(Some("newpass99")).unwrap();
        assert!(service.online_restore(Some("password123")).is_err());

        // 状态：enabled + 有密码
        let status = service.online_status(true).unwrap();
        assert_eq!(status["enabled"], json!(true));
        assert_eq!(status["reachable"], json!(true));
        assert_eq!(status["has_password"], json!(true));

        // 解绑并清空服务器：本地状态归零，服务器上啥也不剩
        service.online_unlink(true).unwrap();
        let st = load_state(&service.ctx).unwrap();
        assert!(!st.enabled);
        assert!(service.ctx.secrets.get(KEY_RECOVERY).unwrap().is_none());
        assert!(service.ctx.secrets.get(KEY_PASSWORD).unwrap().is_none());
        assert!(fake.state().versions.is_empty() && fake.state().id.is_none());
    }

    #[test]
    fn register_requires_password_and_invite_when_server_asks() {
        let (service, _tmp) = service();
        let fake = Fake::start(true);
        seed_server_url(&service, &fake.base);
        assert!(service.online_register(None, "pw").is_err()); // 密码太短
        assert!(service.online_register(None, "password123").is_err()); // 没带邀请码
        fake.state().invites.push("WELCOME".into());
        let out = service.online_register(Some("WELCOME"), "password123").unwrap();
        assert!(out["recovery_key"].as_str().unwrap().starts_with("recovery-key-"));
    }

    #[test]
    fn bind_validates_key_and_password() {
        let (service, _tmp) = service();
        let fake = Fake::start(false);
        seed_server_url(&service, &fake.base);
        add_contact(&service, "y@qq.com", "小杨");
        let reg = service.online_register(None, "password123").unwrap();
        let id = reg["account_id"].as_str().unwrap().to_string();
        let key = reg["recovery_key"].as_str().unwrap().to_string();
        // 只解绑本地（服务器上的数据还在，等同换电脑的起点）
        service.online_unlink(false).unwrap();

        // 恢复密钥不对 → 鉴权失败
        assert!(service.online_bind(&id, "wrong-key", "password123").is_err());
        // 密钥对但密码解不开服务器上的备份 → 拒绝存入
        assert!(service.online_bind(&id, &key, "wrong-password").is_err());
        // 三件套都对 → 绑定成功，之后能用存好的密码恢复
        let me = service.online_bind(&id, &key, "password123").unwrap();
        assert_eq!(me["versions"], json!(1));
        let report = service.online_restore(None).unwrap();
        assert_eq!(report.contacts_kept, 1);
        let st = load_state(&service.ctx).unwrap();
        assert!(st.enabled && st.account_id == id);
    }

    #[test]
    fn operations_require_enabled_state() {
        let (service, _tmp) = service();
        assert!(service.online_upload().is_err());
        assert!(service.online_restore(Some("whatever1")).is_err());
        let status = service.online_status(true).unwrap();
        assert_eq!(status["enabled"], json!(false));
    }

    /// 两台电脑共用一个备份槽位：谁都不会用旧数据盖掉新数据，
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
        let reg = a.online_register(None, "password123").unwrap();
        let id = reg["account_id"].as_str().unwrap().to_string();
        let key = reg["recovery_key"].as_str().unwrap().to_string();
        assert_eq!(fake.state().next_version, 1);

        // 电脑 B：绑定 A 的槽位（last_version=0，没消化过云端内容），只有联系人乙
        b.online_bind(&id, &key, "password123").unwrap();
        add_contact(&b, "y-from-b@qq.com", "乙");
        // B 上传：发现云端 v1 自己没见过 → 先合并（甲进 B 的本地库）→ 推出 v2 = 甲∪乙
        let v2 = b.online_upload().unwrap();
        assert_eq!(v2["version"], json!(2));
        assert!(b.ctx.store.contact_by_email("x-from-a@qq.com").unwrap().is_some());
        // 云端 v2 的密文里两个联系人都在
        {
            let st = fake.state();
            let data: Value = serde_json::from_slice(&decrypt_backup(&st.versions[1], "password123").unwrap()).unwrap();
            let emails: Vec<&str> = data["contacts"].as_array().unwrap().iter().map(|c| c["email"].as_str().unwrap()).collect();
            assert!(emails.contains(&"x-from-a@qq.com") && emails.contains(&"y-from-b@qq.com"));
        }

        // 电脑 A 带着旧认知（只见过 v1）上线并上传：不许盖掉 B 的 v2，
        // 先把 v2 合并进 A（乙进 A 的本地库）→ 推出 v3，两边数据完全收敛
        a.online_upload().unwrap();
        assert!(a.ctx.store.contact_by_email("y-from-b@qq.com").unwrap().is_some());
        assert_eq!(fake.state().next_version, 3);
        {
            let st = fake.state();
            let data: Value = serde_json::from_slice(&decrypt_backup(&st.versions[2], "password123").unwrap()).unwrap();
            let emails: Vec<&str> = data["contacts"].as_array().unwrap().iter().map(|c| c["email"].as_str().unwrap()).collect();
            assert!(emails.contains(&"x-from-a@qq.com") && emails.contains(&"y-from-b@qq.com"));
        }
        // B 也追平（把 v3 合并进本地），之后任意一端再传都不会再有新内容差异
        b.online_upload().unwrap();
        assert!(b.ctx.store.list_accounts().unwrap().len() == a.ctx.store.list_accounts().unwrap().len());
    }

    #[test]
    fn dirty_marks_on_changes() {
        let (service, _tmp) = service();
        add_contact(&service, "z@qq.com", "小赵");
        assert!(service.online.is_dirty());
        service.online.dirty.store(false, Ordering::Relaxed);
        service
            .save_account(&crate::model::AccountInput { email: "b@163.com".into(), auth_code: Some("x".into()), ..Default::default() })
            .unwrap();
        assert!(service.online.is_dirty());
    }
}
