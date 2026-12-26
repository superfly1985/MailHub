//! MailHub 在线备份服务端。零知识设计：客户端加密后才上传，这里只存 `MAILHUBBK1`
//! 开头的密文，数据库里没有任何明文敏感信息，也没有邮箱、手机号这类个人资料。
//!
//! 部署形态：只听 `127.0.0.1`，TLS 终结和限流都由 nginx 负责。
//! 管理有两条路：`/admin` 网页后台（管理员账号 + 会话），SSH 子命令
//! （`mailhub-backupd admin-stats` 等，管理员密码也在这里设：`admin-passwd`）。
//!
//! 两个密钥各管各的：恢复密钥 = 账号凭证（服务器用它认人）；备份密码 = 加密密钥
//! （只存在客户端，服务器永远见不到）。


use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, RawQuery, State};
use axum::http::{header, HeaderName, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use rand::RngCore;
use rusqlite::Connection;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

/// 客户端本地备份文件的魔数；上传的内容必须以它开头，防呆不防伪
const MAGIC: &[u8; 10] = b"MAILHUBBK1";
/// 单份备份上限。真实备份一般几十 KB，留了 20 倍余量防滥用
const MAX_BLOB: usize = 2 * 1024 * 1024;
const MAX_ACCOUNTS: i64 = 50_000;
/// 账号 ID：12 位小写字母数字，去了 0/1/l/o 这类容易看错的字符
const ID_ALPHABET: &[u8] = b"23456789abcdefghjkmnpqrstuvwxyz";

struct Svc {
    db: Mutex<Connection>,
    max_versions: i64,
    started: Instant,
    /// 登录连续失败的内存计数：满 10 次锁 10 分钟。重启清零没关系，
    /// nginx 层还有 10r/m 限速兜底
    login_fails: Mutex<HashMap<String, LoginGuard>>,
}

#[derive(Default)]
struct LoginGuard {
    fails: u32,
    locked_until: Option<Instant>,
}

type S = State<Arc<Svc>>;

// ---------- 工具 ----------

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn sha256_hex(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// 不逐字节短路比较，避免用响应时间猜凭证
fn hash_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn random_chars(n: usize) -> String {
    let mut buf = vec![0u8; n];
    rand::thread_rng().fill_bytes(&mut buf);
    buf.iter().map(|b| ID_ALPHABET[*b as usize % ID_ALPHABET.len()] as char).collect()
}

/// 恢复密钥：32 字节随机数的 base64url（43 字符，无 + / =）
fn random_key() -> String {
    let mut buf = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut buf);
    base64url(&buf)
}

fn base64url(data: &[u8]) -> String {
    const TBL: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        // 数据对齐到低 24 位，移位量 18/12/6/0 才能切出正确的 6 位组
        let n = u32::from_be_bytes([0, chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)]);
        out.push(TBL[(n >> 18) as usize & 63] as char);
        out.push(TBL[(n >> 12) as usize & 63] as char);
        if chunk.len() > 1 {
            out.push(TBL[(n >> 6) as usize & 63] as char);
        }
        if chunk.len() > 2 {
            out.push(TBL[n as usize & 63] as char);
        }
    }
    out
}

/// 统一错误体：{"kind", "message"}，客户端按 kind 分类提示
struct ApiError {
    status: StatusCode,
    kind: &'static str,
    message: String,
}

impl ApiError {
    fn new(status: StatusCode, kind: &'static str, message: impl Into<String>) -> Self {
        Self { status, kind, message: message.into() }
    }
    fn auth() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "auth", "凭证不对，请检查备份 ID 和恢复密钥")
    }
    fn gone(what: &str) -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", what.to_string())
    }
    fn config(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, "config", msg)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "kind": self.kind, "message": self.message }))).into_response()
    }
}

type ApiResult<T> = Result<T, ApiError>;

// ---------- 数据库 ----------

/// 邀请码开关存 config 表，管理员后台可运行时切换；env 只定首次启动的初始值
fn get_invite_required(conn: &Connection) -> bool {
    conn.query_row(
        "SELECT value FROM config WHERE key = 'invite_required'",
        [],
        |r| r.get::<_, String>(0),
    )
    .map(|v| v == "1")
    .unwrap_or(false)
}

fn open_db(path: &PathBuf) -> rusqlite::Result<Connection> {
    let conn = Connection::open(path)?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         CREATE TABLE IF NOT EXISTS accounts(
           id             TEXT PRIMARY KEY,
           key_hash       TEXT NOT NULL,
           status         TEXT NOT NULL DEFAULT 'active',
           created_at     INTEGER NOT NULL,
           last_upload_at INTEGER,
           uploads        INTEGER NOT NULL DEFAULT 0,
           remark         TEXT NOT NULL DEFAULT ''
         );
         CREATE TABLE IF NOT EXISTS versions(
           account_id  TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
           version     INTEGER NOT NULL,
           size        INTEGER NOT NULL,
           uploaded_at INTEGER NOT NULL,
           blob        BLOB NOT NULL,
           PRIMARY KEY(account_id, version)
         );
         CREATE TABLE IF NOT EXISTS invites(
           code       TEXT PRIMARY KEY,
           created_at INTEGER NOT NULL,
           used_at    INTEGER,
           used_by    TEXT
         );
         CREATE TABLE IF NOT EXISTS admins(
           username   TEXT PRIMARY KEY,
           pass_hash  TEXT NOT NULL,
           created_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS admin_sessions(
           token_hash TEXT PRIMARY KEY,
           username   TEXT NOT NULL,
           created_at INTEGER NOT NULL,
           expires_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS config(
           key   TEXT PRIMARY KEY,
           value TEXT NOT NULL
         );",
    )?;
    // 老库没有 remark 列（新库建表时已带）；列已存在时报错，忽略即可
    conn.execute("ALTER TABLE accounts ADD COLUMN remark TEXT NOT NULL DEFAULT ''", []).ok();
    Ok(conn)
}

// ---------- 鉴权 ----------

/// `Authorization: Bearer <备份ID>:<恢复密钥>`，无会话状态，每个请求自带凭证
fn authorize(svc: &Svc, headers: &axum::http::HeaderMap) -> ApiResult<String> {
    let given = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    let Some((id, key)) = given.split_once(':') else {
        return Err(ApiError::auth());
    };
    if id.is_empty() || key.is_empty() {
        return Err(ApiError::auth());
    }
    let conn = svc.db.lock().unwrap();
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT key_hash, status FROM accounts WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok();
    let Some((key_hash, status)) = row else {
        return Err(ApiError::auth());
    };
    if status != "active" {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "disabled",
            "这个备份账号已被停用，请联系管理员",
        ));
    }
    if !hash_eq(&key_hash, &sha256_hex(key)) {
        return Err(ApiError::auth());
    }
    Ok(id.to_string())
}

// ---------- 接口 ----------

async fn health(State(s): S) -> Json<Value> {
    let conn = s.db.lock().unwrap();
    let accounts: i64 = conn
        .query_row("SELECT COUNT(*) FROM accounts", [], |r| r.get(0))
        .unwrap_or(0);
    let bytes: i64 = conn
        .query_row("SELECT COALESCE(SUM(size), 0) FROM versions", [], |r| r.get(0))
        .unwrap_or(0);
    Json(json!({
        "ok": true,
        "version": env!("CARGO_PKG_VERSION"),
        "invite_required": get_invite_required(&conn),
        "accounts": accounts,
        "bytes": bytes,
        "uptime_secs": s.started.elapsed().as_secs(),
    }))
}

/// 注册：生成备份 ID + 恢复密钥。密钥只在这次响应里出现，之后服务器只剩哈希。
/// 帐号满了或需要邀请码时拒绝。
async fn register(State(s): S, body: Bytes) -> ApiResult<Json<Value>> {
    let invite: Option<String> = if body.is_empty() {
        None
    } else {
        serde_json::from_slice::<Value>(&body)
            .ok()
            .and_then(|v| v.get("invite").and_then(Value::as_str).map(str::to_string))
    };
    {
        let conn = s.db.lock().unwrap();
        let accounts: i64 = conn
            .query_row("SELECT COUNT(*) FROM accounts", [], |r| r.get(0))
            .unwrap_or(0);
        if accounts >= MAX_ACCOUNTS {
            return Err(ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "quota",
                "备份服务账号已满，暂时不能注册",
            ));
        }
        if get_invite_required(&conn) {
            let code = invite
                .as_deref()
                .map(str::trim)
                .filter(|c| !c.is_empty())
                .ok_or_else(|| ApiError::config("这个备份服务开启了邀请码，请填写管理员发给你的邀请码"))?;
            let changed = conn
                .execute(
                    "UPDATE invites SET used_at = ?2, used_by = 'client' WHERE code = ?1 AND used_at IS NULL",
                    rusqlite::params![code, now()],
                )
                .unwrap_or(0);
            if changed == 0 {
                return Err(ApiError::config("邀请码不存在或已被使用"));
            }
        }
    }
    let id = random_chars(12);
    let key = random_key();
    {
        let conn = s.db.lock().unwrap();
        conn.execute(
            "INSERT INTO accounts(id, key_hash, created_at) VALUES (?1, ?2, ?3)",
            rusqlite::params![id, sha256_hex(&key), now()],
        )
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "db", format!("写入失败: {e}")))?;
    }
    tracing::info!(target: "mailhub_backupd", "new account registered");
    Ok(Json(json!({ "account_id": id, "recovery_key": key, "max_versions": s.max_versions })))
}

async fn me(State(s): S, headers: axum::http::HeaderMap) -> ApiResult<Json<Value>> {
    let id = authorize(&s, &headers)?;
    let conn = s.db.lock().unwrap();
    let row: (i64, Option<i64>, i64) = conn
        .query_row(
            "SELECT created_at, last_upload_at, uploads FROM accounts WHERE id = ?1",
            [&id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(|_| ApiError::auth())?;
    let (versions, bytes, latest): (i64, i64, i64) = conn
        .query_row(
            "SELECT COUNT(*), COALESCE(SUM(size), 0), COALESCE(MAX(version), 0) FROM versions WHERE account_id = ?1",
            [&id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap_or((0, 0, 0));
    Ok(Json(json!({
        "account_id": id,
        "created_at": row.0,
        "last_upload_at": row.1,
        "uploads": row.2,
        "versions": versions,
        "latest_version": latest,
        "used_bytes": bytes,
        "max_versions": s.max_versions,
        "max_blob_bytes": MAX_BLOB,
    })))
}

/// 上传一份新快照。多台电脑共用一个备份槽位时用「基线版本」防旧数据覆盖新数据：
/// `?base=N` 表示客户端基于第 N 版做的这份快照；服务器最新版已经不是 N 就回 409，
/// 让客户端先拉云端合并再推。`?prune=1`：改过备份密码时用，旧版本全部清掉。
async fn upload(
    State(s): S,
    headers: axum::http::HeaderMap,
    RawQuery(query): RawQuery,
    blob: Bytes,
) -> ApiResult<Json<Value>> {
    let id = authorize(&s, &headers)?;
    if blob.len() > MAX_BLOB {
        return Err(ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "quota", "备份内容超过 2MB 上限"));
    }
    if blob.len() < MAGIC.len() || &blob[..MAGIC.len()] != MAGIC {
        return Err(ApiError::config("这不是 MailHub 的备份文件"));
    }
    let params: Vec<(String, String)> = query
        .as_deref()
        .map(|q| q.split('&').filter_map(|p| p.split_once('=').map(|(k, v)| (k.to_string(), v.to_string()))).collect())
        .unwrap_or_default();
    let prune = params.iter().any(|(k, v)| k == "prune" && matches!(v.as_str(), "1" | "true"));
    let base = params.iter().find(|(k, _)| k == "base").and_then(|(_, v)| v.parse::<i64>().ok());
    let size = blob.len() as i64;
    let ts = now();
    let conn = s.db.lock().unwrap();
    let latest: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(version), 0) FROM versions WHERE account_id = ?1",
            [&id],
            |r| r.get(0),
        )
        .unwrap_or(0);
    // 基线对不上说明别的设备上传过：拒绝，别让旧快照盖住新快照
    if let Some(b) = base {
        if b != latest {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "conflict",
                "服务器上有更新的备份版本，先把云端最新版合并到本机再上传",
            ));
        }
    }
    let next = latest + 1;
    conn.execute(
        "INSERT INTO versions(account_id, version, size, uploaded_at, blob) VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![id, next, size, ts, &blob[..]],
    )
    .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "db", format!("写入失败: {e}")))?;
    if prune {
        conn.execute(
            "DELETE FROM versions WHERE account_id = ?1 AND version < ?2",
            rusqlite::params![id, next],
        )
        .ok();
    } else {
        // 只留最近 N 份，老的顺手删掉
        conn.execute(
            "DELETE FROM versions WHERE account_id = ?1 AND version <= ?2 - ?3",
            rusqlite::params![id, next, s.max_versions],
        )
        .ok();
    }
    conn.execute(
        "UPDATE accounts SET last_upload_at = ?2, uploads = uploads + 1 WHERE id = ?1",
        rusqlite::params![id, ts],
    )
    .ok();
    tracing::info!(target: "mailhub_backupd", account = %id, size, version = next, "uploaded");
    Ok(Json(json!({ "version": next, "size": size, "max_versions": s.max_versions })))
}

async fn versions(State(s): S, headers: axum::http::HeaderMap) -> ApiResult<Json<Value>> {
    let id = authorize(&s, &headers)?;
    let conn = s.db.lock().unwrap();
    let mut stmt = conn
        .prepare("SELECT version, size, uploaded_at FROM versions WHERE account_id = ?1 ORDER BY version DESC")
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "db", format!("{e}")))?;
    let rows: Vec<Value> = stmt
        .query_map([&id], |r| {
            Ok(json!({ "version": r.get::<_, i64>(0)?, "size": r.get::<_, i64>(1)?, "uploaded_at": r.get::<_, i64>(2)? }))
        })
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "db", format!("{e}")))?
        .filter_map(Result::ok)
        .collect();
    Ok(Json(Value::Array(rows)))
}

async fn download_latest(State(s): S, headers: axum::http::HeaderMap) -> ApiResult<Response> {
    let id = authorize(&s, &headers)?;
    let conn = s.db.lock().unwrap();
    let (ver, blob): (i64, Vec<u8>) = conn
        .query_row(
            "SELECT version, blob FROM versions WHERE account_id = ?1 ORDER BY version DESC LIMIT 1",
            [&id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|_| ApiError::gone("这个账号还没有上传过备份"))?;
    Ok(blob_response(ver, blob))
}

async fn download_version(
    State(s): S,
    headers: axum::http::HeaderMap,
    axum::extract::Path(version): axum::extract::Path<i64>,
) -> ApiResult<Response> {
    let id = authorize(&s, &headers)?;
    let conn = s.db.lock().unwrap();
    let (ver, blob): (i64, Vec<u8>) = conn
        .query_row(
            "SELECT version, blob FROM versions WHERE account_id = ?1 AND version = ?2",
            rusqlite::params![id, version],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|_| ApiError::gone("没有这个版本"))?;
    Ok(blob_response(ver, blob))
}

fn blob_response(version: i64, blob: Vec<u8>) -> Response {
    let mut resp = (StatusCode::OK, blob).into_response();
    if let Ok(h) = axum::http::HeaderValue::from_str(&version.to_string()) {
        resp.headers_mut().insert(HeaderName::from_static("x-backup-version"), h);
    }
    resp
}

/// 解绑：删光这个账号的全部数据，立即生效
async fn unlink(State(s): S, headers: axum::http::HeaderMap) -> ApiResult<Json<Value>> {
    let id = authorize(&s, &headers)?;
    let conn = s.db.lock().unwrap();
    conn.execute("DELETE FROM versions WHERE account_id = ?1", [&id]).ok();
    conn.execute("DELETE FROM accounts WHERE id = ?1", [&id]).ok();
    tracing::info!(target: "mailhub_backupd", "account deleted by client");
    Ok(Json(json!({ "ok": true })))
}

// ---------- 管理后台（网页 + 会话） ----------

const ADMIN_COOKIE: &str = "mailhub_admin";
/// 会话有效期 12 小时；每日凌晨的重启不会挤掉登录
const SESSION_TTL: i64 = 12 * 3600;

/// 设管理员密码（bcrypt cost 10）。CLI `admin-passwd` 和测试共用。
pub fn set_admin_password(db: &Connection, username: &str, password: &str) -> Result<(), String> {
    let username = username.trim();
    if username.is_empty() || username.len() > 32 {
        return Err("用户名不能为空且不超过 32 字符".into());
    }
    if password.len() < 8 {
        return Err("密码至少 8 位".into());
    }
    let pass_hash = bcrypt::hash(password, 10).map_err(|e| format!("哈希失败: {e}"))?;
    db.execute(
        "INSERT INTO admins(username, pass_hash, created_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(username) DO UPDATE SET pass_hash = excluded.pass_hash",
        rusqlite::params![username, pass_hash, now()],
    )
    .map_err(|e| format!("写入失败: {e}"))?;
    // 换密码后旧会话全部作废（包括网页端正登录着的）
    db.execute("DELETE FROM admin_sessions WHERE username = ?1", [username])
        .map_err(|e| format!("清理会话失败: {e}"))?;
    Ok(())
}

/// 从 Cookie 里取会话；返回 (会话令牌, 用户名)。过期会话顺带清掉。
fn admin_session(svc: &Svc, headers: &axum::http::HeaderMap) -> Option<(String, String)> {
    let cookie = headers.get(header::COOKIE)?.to_str().ok()?;
    let token = cookie
        .split(';')
        .map(str::trim)
        .find_map(|c| c.strip_prefix(ADMIN_COOKIE)?.strip_prefix('='))?;
    if token.len() < 32 {
        return None;
    }
    let conn = svc.db.lock().unwrap();
    let ts = now();
    conn.execute("DELETE FROM admin_sessions WHERE expires_at <= ?1", [ts]).ok();
    let row: Option<(i64, String)> = conn
        .query_row(
            "SELECT expires_at, username FROM admin_sessions WHERE token_hash = ?1",
            [sha256_hex(token)],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok();
    match row {
        Some((expires_at, username)) if expires_at > ts => Some((token.to_string(), username)),
        _ => None,
    }
}

fn require_admin(svc: &Svc, headers: &axum::http::HeaderMap) -> ApiResult<(String, String)> {
    admin_session(svc, headers)
        .ok_or_else(|| ApiError::new(StatusCode::UNAUTHORIZED, "auth", "管理后台需要先登录"))
}

fn parse_json(body: &Bytes) -> ApiResult<Value> {
    serde_json::from_slice(body)
        .map_err(|_| ApiError::config("请求体不是合法的 JSON"))
}

/// GET /admin：登录了出控制台，没登录出登录页。页面本身不带数据，数据走 /admin/api/*。
async fn admin_page(State(s): S, headers: axum::http::HeaderMap) -> Response {
    if admin_session(&s, &headers).is_some() {
        Html(ADMIN_CONSOLE_HTML).into_response()
    } else {
        Html(ADMIN_LOGIN_HTML).into_response()
    }
}

async fn admin_login(State(s): S, body: Bytes) -> ApiResult<Response> {
    let payload = parse_json(&body)?;
    let username = payload["username"].as_str().unwrap_or("").trim().to_string();
    let password = payload["password"].as_str().unwrap_or("").to_string();
    if username.is_empty() || password.is_empty() {
        return Err(ApiError::config("用户名和密码都不能为空"));
    }

    // 连续失败锁 10 分钟；锁持有期间不做 bcrypt（顺便挡掉撞库的固定耗时探测）
    {
        let mut fails = s.login_fails.lock().unwrap();
        let entry = fails.entry(username.clone()).or_default();
        if let Some(until) = entry.locked_until {
            if until > Instant::now() {
                return Err(ApiError::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    "throttle",
                    "尝试次数过多，请 10 分钟后再试",
                ));
            }
        }
        let ok = {
            let conn = s.db.lock().unwrap();
            let hash: Option<String> = conn
                .query_row(
                    "SELECT pass_hash FROM admins WHERE username = ?1",
                    [&username],
                    |r| r.get(0),
                )
                .ok();
            match hash {
                Some(h) => bcrypt::verify(&password, &h).unwrap_or(false),
                None => false,
            }
        };
        if !ok {
            entry.fails += 1;
            if entry.fails >= 10 {
                entry.locked_until = Some(Instant::now() + Duration::from_secs(600));
                entry.fails = 0;
            }
            return Err(ApiError::new(StatusCode::UNAUTHORIZED, "auth", "用户名或密码不对"));
        }
        fails.remove(&username);
    }

    let token = random_key();
    let ts = now();
    {
        let conn = s.db.lock().unwrap();
        conn.execute("DELETE FROM admin_sessions WHERE expires_at <= ?1", [ts]).ok();
        conn.execute(
            "INSERT INTO admin_sessions(token_hash, username, created_at, expires_at) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![sha256_hex(&token), username, ts, ts + SESSION_TTL],
        )
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "db", format!("写入失败: {e}")))?;
    }
    tracing::info!(target: "mailhub_backupd", admin = %username, "admin login");
    let cookie = format!(
        "{ADMIN_COOKIE}={token}; HttpOnly; Secure; SameSite=Strict; Path=/admin; Max-Age={SESSION_TTL}"
    );
    let mut resp = Json(json!({ "ok": true, "username": username })).into_response();
    if let Ok(v) = axum::http::HeaderValue::from_str(&cookie) {
        resp.headers_mut().append(header::SET_COOKIE, v);
    }
    Ok(resp)
}

async fn admin_logout(State(s): S, headers: axum::http::HeaderMap) -> Response {
    if let Some((token, _)) = admin_session(&s, &headers) {
        let conn = s.db.lock().unwrap();
        conn.execute("DELETE FROM admin_sessions WHERE token_hash = ?1", [sha256_hex(&token)]).ok();
    }
    let cookie = format!("{ADMIN_COOKIE}=; HttpOnly; Secure; SameSite=Strict; Path=/admin; Max-Age=0");
    let mut resp = Json(json!({ "ok": true })).into_response();
    if let Ok(v) = axum::http::HeaderValue::from_str(&cookie) {
        resp.headers_mut().append(header::SET_COOKIE, v);
    }
    resp
}

async fn admin_stats(State(s): S, headers: axum::http::HeaderMap) -> ApiResult<Json<Value>> {
    let (_, username) = require_admin(&s, &headers)?;
    let conn = s.db.lock().unwrap();
    let accounts: i64 = conn.query_row("SELECT COUNT(*) FROM accounts", [], |r| r.get(0)).unwrap_or(0);
    let versions: i64 = conn.query_row("SELECT COUNT(*) FROM versions", [], |r| r.get(0)).unwrap_or(0);
    let bytes: i64 = conn
        .query_row("SELECT COALESCE(SUM(size), 0) FROM versions", [], |r| r.get(0))
        .unwrap_or(0);
    let invites_left: i64 = conn
        .query_row("SELECT COUNT(*) FROM invites WHERE used_at IS NULL", [], |r| r.get(0))
        .unwrap_or(0);
    Ok(Json(json!({
        "username": username,
        "accounts": accounts,
        "versions": versions,
        "bytes": bytes,
        "invites_left": invites_left,
        "invite_required": get_invite_required(&conn),
        "uptime_secs": s.started.elapsed().as_secs(),
        "server_version": env!("CARGO_PKG_VERSION"),
        "max_versions": s.max_versions,
    })))
}

async fn admin_accounts(State(s): S, headers: axum::http::HeaderMap) -> ApiResult<Json<Value>> {
    require_admin(&s, &headers)?;
    let conn = s.db.lock().unwrap();
    let mut stmt = conn
        .prepare(
            "SELECT a.id, a.status, a.created_at, a.last_upload_at, a.uploads, a.remark,
                    COUNT(v.version), COALESCE(SUM(v.size), 0)
             FROM accounts a LEFT JOIN versions v ON v.account_id = a.id
             GROUP BY a.id ORDER BY a.created_at DESC",
        )
        .map_err(db_err)?;
    let rows: Vec<Value> = stmt
        .query_map([], |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "status": r.get::<_, String>(1)?,
                "created_at": r.get::<_, i64>(2)?,
                "last_upload_at": r.get::<_, Option<i64>>(3)?,
                "uploads": r.get::<_, i64>(4)?,
                "remark": r.get::<_, String>(5)?,
                "versions": r.get::<_, i64>(6)?,
                "bytes": r.get::<_, i64>(7)?,
            }))
        })
        .map_err(db_err)?
        .filter_map(Result::ok)
        .collect();
    Ok(Json(json!({ "accounts": rows })))
}

async fn admin_account_status(
    State(s): S,
    headers: axum::http::HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    require_admin(&s, &headers)?;
    let payload = parse_json(&body)?;
    let status = payload["status"].as_str().unwrap_or("").to_string();
    if status != "active" && status != "disabled" {
        return Err(ApiError::config("status 只能是 active 或 disabled"));
    }
    let conn = s.db.lock().unwrap();
    let n = conn
        .execute("UPDATE accounts SET status = ?2 WHERE id = ?1", rusqlite::params![id, status])
        .map_err(db_err)?;
    if n == 0 {
        return Err(ApiError::gone("没有这个账号"));
    }
    tracing::info!(target: "mailhub_backupd", account = %id, status, "admin set status");
    Ok(Json(json!({ "ok": true, "status": status })))
}

async fn admin_account_delete(
    State(s): S,
    headers: axum::http::HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> ApiResult<Json<Value>> {
    require_admin(&s, &headers)?;
    let conn = s.db.lock().unwrap();
    conn.execute("DELETE FROM versions WHERE account_id = ?1", [&id]).map_err(db_err)?;
    let n = conn.execute("DELETE FROM accounts WHERE id = ?1", [&id]).map_err(db_err)?;
    if n == 0 {
        return Err(ApiError::gone("没有这个账号"));
    }
    tracing::info!(target: "mailhub_backupd", account = %id, "admin deleted account");
    Ok(Json(json!({ "ok": true })))
}

/// GET 列出未用邀请码；POST 生成新的
async fn admin_invites(
    State(s): S,
    headers: axum::http::HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    require_admin(&s, &headers)?;
    let conn = s.db.lock().unwrap();
    if body.is_empty() {
        let mut stmt = conn
            .prepare("SELECT code, created_at FROM invites WHERE used_at IS NULL ORDER BY created_at DESC LIMIT 100")
            .map_err(db_err)?;
        let rows: Vec<Value> = stmt
            .query_map([], |r| {
                Ok(json!({ "code": r.get::<_, String>(0)?, "created_at": r.get::<_, i64>(1)? }))
            })
            .map_err(db_err)?
            .filter_map(Result::ok)
            .collect();
        return Ok(Json(json!({ "invites": rows })));
    }
    let count = parse_json(&body)?["count"].as_u64().unwrap_or(1).min(50) as usize;
    let mut codes = Vec::with_capacity(count);
    for _ in 0..count {
        let code = random_chars(10);
        conn.execute(
            "INSERT INTO invites(code, created_at) VALUES (?1, ?2)",
            rusqlite::params![code, now()],
        )
        .map_err(db_err)?;
        codes.push(code);
    }
    tracing::info!(target: "mailhub_backupd", count, "admin created invites");
    Ok(Json(json!({ "codes": codes })))
}

fn db_err(e: rusqlite::Error) -> ApiError {
    ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "db", format!("数据库错误: {e}"))
}

/// POST /admin/api/config：运行时开关邀请码。关掉即宽松注册，知道地址就能开账号
/// （nginx 限速 + MAX_ACCOUNTS 上限兜底）；滥用时后台一键关回。
async fn admin_config(State(s): S, headers: axum::http::HeaderMap, body: Bytes) -> ApiResult<Json<Value>> {
    require_admin(&s, &headers)?;
    let on = parse_json(&body)?["invite_required"]
        .as_bool()
        .ok_or_else(|| ApiError::config("invite_required 必须是布尔值"))?;
    let conn = s.db.lock().unwrap();
    conn.execute(
        "INSERT INTO config(key, value) VALUES ('invite_required', ?1)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [if on { "1" } else { "0" }],
    )
    .map_err(db_err)?;
    tracing::info!(target: "mailhub_backupd", invite_required = on, "admin toggled invite");
    Ok(Json(json!({ "ok": true, "invite_required": on })))
}

/// GET /admin/api/accounts/{id}：档案。只有元数据和版本清单，密文不在这里出
async fn admin_account_detail(
    State(s): S,
    headers: axum::http::HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> ApiResult<Json<Value>> {
    require_admin(&s, &headers)?;
    let conn = s.db.lock().unwrap();
    let row: (String, i64, Option<i64>, i64, String) = conn
        .query_row(
            "SELECT status, created_at, last_upload_at, uploads, remark FROM accounts WHERE id = ?1",
            [&id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .map_err(|_| ApiError::gone("没有这个账号"))?;
    let mut stmt = conn
        .prepare("SELECT version, size, uploaded_at FROM versions WHERE account_id = ?1 ORDER BY version DESC")
        .map_err(db_err)?;
    let versions: Vec<Value> = stmt
        .query_map([&id], |r| {
            Ok(json!({
                "version": r.get::<_, i64>(0)?,
                "size": r.get::<_, i64>(1)?,
                "uploaded_at": r.get::<_, i64>(2)?,
            }))
        })
        .map_err(db_err)?
        .filter_map(Result::ok)
        .collect();
    Ok(Json(json!({
        "id": id,
        "status": row.0,
        "created_at": row.1,
        "last_upload_at": row.2,
        "uploads": row.3,
        "remark": row.4,
        "versions": versions,
    })))
}

/// POST /admin/api/accounts/{id}/remark：给档案写备注（比如用户邮箱 + 设备名）
async fn admin_account_remark(
    State(s): S,
    headers: axum::http::HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    require_admin(&s, &headers)?;
    let remark = parse_json(&body)?["remark"].as_str().unwrap_or("").trim().to_string();
    if remark.len() > 100 {
        return Err(ApiError::config("备注最长 100 字符"));
    }
    let conn = s.db.lock().unwrap();
    let n = conn
        .execute("UPDATE accounts SET remark = ?2 WHERE id = ?1", rusqlite::params![id, remark])
        .map_err(db_err)?;
    if n == 0 {
        return Err(ApiError::gone("没有这个账号"));
    }
    Ok(Json(json!({ "ok": true, "remark": remark })))
}

/// POST /admin/api/accounts/{id}/reset：找回流程。换新恢复密钥 + 清空云端版本。
/// 旧密文没有备份密码本来也解不开，清掉省空间；用户拿新密钥在客户端重新绑定、设新密码。
async fn admin_account_reset(
    State(s): S,
    headers: axum::http::HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> ApiResult<Json<Value>> {
    require_admin(&s, &headers)?;
    let key = random_key();
    let conn = s.db.lock().unwrap();
    let n = conn
        .execute(
            "UPDATE accounts SET key_hash = ?2, status = 'active', last_upload_at = NULL, uploads = 0 WHERE id = ?1",
            rusqlite::params![id, sha256_hex(&key)],
        )
        .map_err(db_err)?;
    if n == 0 {
        return Err(ApiError::gone("没有这个账号"));
    }
    conn.execute("DELETE FROM versions WHERE account_id = ?1", [&id]).map_err(db_err)?;
    tracing::info!(target: "mailhub_backupd", account = %id, "admin reset credentials");
    Ok(Json(json!({ "ok": true, "recovery_key": key })))
}

/// GET /admin/api/accounts/{id}/versions/{version}：下载密文快照（version=latest 取最新）。
/// 管理员拿到的同样是密文，只有用户的备份密码能解开——恢复还是要用户在客户端做。
async fn admin_version_download(
    State(s): S,
    headers: axum::http::HeaderMap,
    axum::extract::Path((id, version)): axum::extract::Path<(String, String)>,
) -> ApiResult<Response> {
    require_admin(&s, &headers)?;
    let conn = s.db.lock().unwrap();
    let (ver, blob): (i64, Vec<u8>) = if version == "latest" {
        conn.query_row(
            "SELECT version, blob FROM versions WHERE account_id = ?1 ORDER BY version DESC LIMIT 1",
            [&id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|_| ApiError::gone("这个账号还没有云端版本"))?
    } else {
        let v: i64 = version.parse().map_err(|_| ApiError::config("版本号不合法"))?;
        conn.query_row(
            "SELECT version, blob FROM versions WHERE account_id = ?1 AND version = ?2",
            rusqlite::params![id, v],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|_| ApiError::gone("没有这个版本"))?
    };
    Ok(blob_response(ver, blob))
}

/// 页面是静态壳，数据全部走 /admin/api/*；不引外部资源，管理员页面也要能离线打开
const ADMIN_LOGIN_HTML: &str = r#"<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>MailHub 备份管理后台</title>
<style>
:root { color-scheme: light; }
* { box-sizing: border-box; margin: 0; }
body { font-family: system-ui, "Microsoft YaHei", sans-serif; background: #f4f5f7; color: #1f2329; min-height: 100vh; display: flex; align-items: center; justify-content: center; }
.card { background: #fff; border: 1px solid #e0e2e8; border-radius: 12px; padding: 40px; width: 360px; }
h1 { font-size: 20px; margin-bottom: 4px; }
.sub { color: #646a73; font-size: 13px; margin-bottom: 24px; }
label { display: block; font-size: 13px; color: #41464f; margin: 12px 0 4px; }
input { width: 100%; padding: 9px 12px; border: 1px solid #c9cdd4; border-radius: 8px; font-size: 14px; }
input:focus { outline: none; border-color: #2563eb; box-shadow: 0 0 0 3px rgba(37, 99, 235, .15); }
button { margin-top: 20px; width: 100%; padding: 10px; background: #2563eb; color: #fff; border: 0; border-radius: 8px; font-size: 14px; cursor: pointer; }
button:hover { background: #1d4ed8; }
.err { color: #d92d20; font-size: 13px; margin-top: 12px; min-height: 18px; }
</style>
</head>
<body>
<main class="card">
<h1>MailHub 备份管理后台</h1>
<p class="sub">在线备份服务端 · 仅限管理员</p>
<form id="f">
<label>用户名<input id="u" autocomplete="username" required></label>
<label>密码<input id="p" type="password" autocomplete="current-password" required></label>
<button>登录</button>
<p class="err" id="err"></p>
</form>
</main>
<script>
document.getElementById("f").addEventListener("submit", async (e) => {
  e.preventDefault();
  const err = document.getElementById("err");
  err.textContent = "";
  try {
    const r = await fetch("/admin/api/login", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        username: document.getElementById("u").value.trim(),
        password: document.getElementById("p").value,
      }),
    });
    if (r.ok) { location.reload(); return; }
    const data = await r.json().catch(() => ({}));
    err.textContent = data.message || "登录失败";
  } catch (ex) { err.textContent = "网络错误"; }
});
</script>
</body>
</html>
"#;

const ADMIN_CONSOLE_HTML: &str = r#"<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>MailHub 备份管理后台</title>
<style>
:root { color-scheme: light; }
* { box-sizing: border-box; margin: 0; }
body { font-family: system-ui, "Microsoft YaHei", sans-serif; background: #f4f5f7; color: #1f2329; font-size: 14px; }
header { display: flex; align-items: center; gap: 12px; padding: 12px 24px; background: #fff; border-bottom: 1px solid #e0e2e8; position: sticky; top: 0; }
header h1 { font-size: 16px; font-weight: 600; }
header .who { color: #646a73; font-size: 13px; }
header .spacer { flex: 1; }
header button { padding: 6px 14px; background: #fff; color: #41464f; border: 1px solid #c9cdd4; border-radius: 8px; cursor: pointer; font-size: 13px; }
header button:hover { border-color: #2563eb; color: #2563eb; }
main { max-width: 1080px; margin: 24px auto; padding: 0 24px; }
.cards { display: grid; grid-template-columns: repeat(auto-fit, minmax(150px, 1fr)); gap: 12px; margin-bottom: 24px; }
.card { background: #fff; border: 1px solid #e0e2e8; border-radius: 10px; padding: 14px 16px; }
.card .k { color: #646a73; font-size: 12px; margin-bottom: 6px; }
.card .v { font-size: 22px; font-weight: 600; font-variant-numeric: tabular-nums; }
section { background: #fff; border: 1px solid #e0e2e8; border-radius: 10px; padding: 18px 20px; margin-bottom: 20px; }
section h2 { font-size: 15px; margin-bottom: 14px; }
table { width: 100%; border-collapse: collapse; }
th { text-align: left; font-size: 12px; color: #646a73; font-weight: 500; padding: 6px 8px; border-bottom: 1px solid #e0e2e8; }
td { padding: 8px; border-bottom: 1px solid #f0f1f3; font-variant-numeric: tabular-nums; }
td.id { font-family: ui-monospace, Consolas, monospace; font-size: 13px; }
.badge { display: inline-block; padding: 2px 10px; border-radius: 999px; font-size: 12px; }
.badge.ok { background: #e8f5ee; color: #157347; }
.badge.off { background: #f0f1f3; color: #646a73; }
.rowbtn { padding: 4px 10px; margin-right: 6px; background: #fff; border: 1px solid #c9cdd4; border-radius: 6px; font-size: 12px; cursor: pointer; color: #41464f; text-decoration: none; display: inline-block; }
.rowbtn:hover { border-color: #2563eb; color: #2563eb; }
.rowbtn.danger:hover { border-color: #d92d20; color: #d92d20; }
.rowbtn.warn:hover { border-color: #b54708; color: #b54708; }
.invline { font-family: ui-monospace, Consolas, monospace; padding: 6px 10px; background: #f4f5f7; border-radius: 6px; display: inline-block; margin: 4px 6px 0 0; font-size: 13px; }
.hint { color: #646a73; font-size: 12px; margin-top: 10px; }
.genbar { display: flex; align-items: center; gap: 10px; margin: 10px 0; flex-wrap: wrap; }
.genbar select, .genbar button { padding: 6px 12px; border-radius: 8px; border: 1px solid #c9cdd4; font-size: 13px; }
.genbar button { background: #2563eb; color: #fff; border: 0; cursor: pointer; }
.genbar button:hover { background: #1d4ed8; }
.genbar button.toggle { background: #fff; color: #41464f; border: 1px solid #c9cdd4; }
.genbar button.toggle:hover { border-color: #2563eb; color: #2563eb; }
.empty { color: #646a73; padding: 12px 0; }
.kv { display: grid; grid-template-columns: 130px 1fr; gap: 6px 12px; font-size: 13px; margin-bottom: 14px; }
.kv .k { color: #646a73; }
.remarkbar { display: flex; gap: 8px; margin: 12px 0; }
.remarkbar input { flex: 1; max-width: 360px; padding: 7px 10px; border: 1px solid #c9cdd4; border-radius: 8px; font-size: 13px; }
.remarkbar button { padding: 7px 14px; background: #2563eb; color: #fff; border: 0; border-radius: 8px; cursor: pointer; font-size: 13px; }
.keybox { background: #fffbe6; border: 1px solid #f5c33b; border-radius: 10px; padding: 16px 18px; margin-bottom: 20px; }
.keybox .code { font-family: ui-monospace, Consolas, monospace; font-size: 16px; padding: 8px 12px; background: #fff; border: 1px dashed #f5c33b; border-radius: 8px; display: inline-block; margin: 8px 0; user-select: all; }
.warn { color: #b54708; font-size: 13px; margin-top: 6px; }
</style>
</head>
<body>
<header>
<h1>MailHub 备份管理后台</h1>
<span class="who" id="who"></span>
<span class="spacer"></span>
<button id="out">退出登录</button>
</header>
<main>
<div class="keybox" id="resetBox" hidden>
<b>重置完成 — 新恢复密钥（只显示这一次）</b>
<div class="code" id="resetKey"></div>
<p class="hint">让用户在 MailHub 客户端「在线备份 → 登录已有备份」里填这个恢复密钥，然后设置新的备份密码；设好后客户端会立刻上传第一份新快照。</p>
</div>
<section class="cards" id="stats"></section>
<section>
<h2>备份账号</h2>
<table>
<thead><tr><th>备份 ID</th><th>备注</th><th>状态</th><th>创建时间</th><th>上次上传</th><th>上传次数</th><th>云端版本</th><th>占用</th><th>操作</th></tr></thead>
<tbody id="acc"></tbody>
</table>
<p class="empty" id="accEmpty" hidden>还没有备份账号。</p>
<div id="detail"></div>
</section>
<section>
<h2>邀请码与注册</h2>
<div class="genbar">
<button class="toggle" id="toggle"></button>
<span>当前：<b id="ir"></b></span>
</div>
<div class="genbar">
生成
<select id="n"><option value="1">1 个</option><option value="5">5 个</option><option value="10">10 个</option></select>
<button id="gen">生成邀请码</button>
</div>
<div id="fresh"></div>
<div id="codes"></div>
<p class="hint">关掉邀请码即宽松注册：知道服务地址的任何人都能开账号（有总量和限速兜底）。发现滥用可随时在这里关回。</p>
</section>
</main>
<script>
const $ = (id) => document.getElementById(id);
const fB = (n) => n < 1024 ? n + " B" : n < 1048576 ? (n / 1024).toFixed(1) + " KB" : (n / 1048576).toFixed(1) + " MB";
const fT = (t) => t ? new Date(t * 1000).toLocaleString("zh-CN", { hour12: false }) : "从未上传";
let inviteRequired = null;
async function api(url, opt) {
  const r = await fetch(url, opt);
  if (r.status === 401) { location.reload(); return; }
  const data = await r.json().catch(() => ({}));
  if (!r.ok) { alert(data.message || "请求失败"); throw new Error(data.kind || r.status); }
  return data;
}
function badge(status) {
  const s = document.createElement("span");
  s.className = "badge " + (status === "active" ? "ok" : "off");
  s.textContent = status === "active" ? "正常" : "已停用";
  return s;
}
function cell(text, cls) {
  const td = document.createElement("td");
  td.textContent = text;
  if (cls) td.className = cls;
  return td;
}
function rowBtn(text, cls, fn) {
  const b = document.createElement("button");
  b.className = "rowbtn" + (cls ? " " + cls : "");
  b.textContent = text;
  b.addEventListener("click", fn);
  return b;
}
async function loadStats() {
  const d = await api("/admin/api/stats");
  $("who").textContent = "管理员：" + d.username;
  inviteRequired = d.invite_required;
  const t = $("toggle");
  t.textContent = d.invite_required ? "关闭邀请码（改为宽松注册）" : "开启邀请码";
  $("ir").textContent = d.invite_required
    ? "注册必须使用邀请码"
    : "宽松注册，无需邀请码";
  const items = [
    ["备份账号", d.accounts],
    ["云端快照", d.versions],
    ["占用空间", fB(d.bytes)],
    ["未用邀请码", d.invites_left],
    ["每账号保留版本", d.max_versions],
    ["服务版本", "v" + d.server_version],
  ];
  $("stats").replaceChildren(...items.map(([k, v]) => {
    const c = document.createElement("div");
    c.className = "card";
    const kk = document.createElement("div"); kk.className = "k"; kk.textContent = k;
    const vv = document.createElement("div"); vv.className = "v"; vv.textContent = v;
    c.append(kk, vv);
    return c;
  }));
}
async function loadAccounts() {
  const d = await api("/admin/api/accounts");
  const tbody = $("acc");
  $("accEmpty").hidden = d.accounts.length > 0;
  tbody.replaceChildren(...d.accounts.map((a) => {
    const tr = document.createElement("tr");
    tr.append(
      cell(a.id, "id"),
      cell(a.remark || ""),
      (() => { const td = document.createElement("td"); td.append(badge(a.status)); return td; })(),
      cell(fT(a.created_at)),
      cell(fT(a.last_upload_at)),
      cell(a.uploads),
      cell(a.versions),
      cell(fB(a.bytes)),
    );
    const ops = document.createElement("td");
    ops.append(rowBtn("档案", "", () => showDetail(a.id)));
    ops.append(rowBtn("重置", "warn", () => resetAccount(a.id)));
    ops.append(rowBtn(a.status === "active" ? "停用" : "启用", "", async () => {
      await api("/admin/api/accounts/" + a.id + "/status", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ status: a.status === "active" ? "disabled" : "active" }),
      });
      loadAccounts(); loadStats();
    }));
    ops.append(rowBtn("删除", "danger", async () => {
      if (!confirm("删除后账号 " + a.id + " 的全部密文立即清除且无法恢复，确定吗？")) return;
      await api("/admin/api/accounts/" + a.id, { method: "DELETE" });
      $("detail").replaceChildren();
      loadAccounts(); loadStats();
    }));
    return tr;
  }));
}
async function showDetail(id) {
  const d = await api("/admin/api/accounts/" + id);
  const box = $("detail");
  box.replaceChildren();
  const sec = document.createElement("section");
  const h = document.createElement("h2");
  h.textContent = "档案 " + d.id;
  sec.append(h);
  const kv = document.createElement("div");
  kv.className = "kv";
  const rows = [
    ["状态", d.status === "active" ? "正常" : "已停用"],
    ["备注", d.remark || "（未填写）"],
    ["创建时间", fT(d.created_at)],
    ["上次上传", fT(d.last_upload_at)],
    ["累计上传", d.uploads + " 次"],
    ["云端版本数", d.versions.length],
  ];
  for (const [k, v] of rows) {
    const kk = document.createElement("div"); kk.className = "k"; kk.textContent = k;
    const vv = document.createElement("div"); vv.textContent = v;
    kv.append(kk, vv);
  }
  sec.append(kv);
  const bar = document.createElement("div");
  bar.className = "remarkbar";
  const inp = document.createElement("input");
  inp.placeholder = "备注：用户邮箱、设备名等（最长 100 字）";
  inp.maxLength = 100;
  inp.value = d.remark || "";
  const save = document.createElement("button");
  save.textContent = "保存备注";
  save.addEventListener("click", async () => {
    await api("/admin/api/accounts/" + id + "/remark", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ remark: inp.value }),
    });
    loadAccounts(); showDetail(id);
  });
  bar.append(inp, save);
  sec.append(bar);
  const table = document.createElement("table");
  const thead = document.createElement("thead");
  thead.innerHTML = "<tr><th>版本</th><th>大小</th><th>上传时间</th><th>下载密文</th></tr>";
  table.append(thead);
  const tbody = document.createElement("tbody");
  d.versions.forEach((v, i) => {
    const tr = document.createElement("tr");
    tr.append(
      cell(i === 0 ? v.version + "（最新）" : v.version),
      cell(fB(v.size)),
      cell(fT(v.uploaded_at)),
    );
    const td = document.createElement("td");
    const a = document.createElement("a");
    a.className = "rowbtn";
    a.href = "/admin/api/accounts/" + id + "/versions/" + v.version;
    a.textContent = "下载";
    td.append(a);
    tr.append(td);
    tbody.append(tr);
  });
  if (!d.versions.length) {
    const tr = document.createElement("tr");
    const td = document.createElement("td");
    td.colSpan = 4; td.className = "empty"; td.textContent = "这个账号还没有云端版本。";
    tr.append(td); tbody.append(tr);
  }
  table.append(tbody);
  sec.append(table);
  const close = document.createElement("p");
  close.className = "hint";
  close.textContent = "下载的是加密快照：只有用户的备份密码能解开。帮用户恢复时把文件交给对方，在客户端导入或解密。";
  sec.append(close);
  box.append(sec);
  sec.scrollIntoView({ behavior: "smooth", block: "nearest" });
}
async function resetAccount(id) {
  if (!confirm("重置 " + id + "：生成新恢复密钥并清空云端全部版本。\n旧密文没有备份密码无法解密（用户连密码都丢了，留着也是死数据）；重置后用户用新密钥重新绑定、设置新密码。确定吗？")) return;
  const d = await api("/admin/api/accounts/" + id + "/reset", { method: "POST" });
  $("resetKey").textContent = d.recovery_key;
  $("resetBox").hidden = false;
  $("resetBox").scrollIntoView({ behavior: "smooth" });
  loadAccounts(); loadStats();
}
async function loadInvites() {
  const d = await api("/admin/api/invites");
  const box = $("codes");
  box.replaceChildren();
  if (!d.invites.length) {
    const p = document.createElement("p"); p.className = "empty"; p.textContent = "没有未使用的邀请码。";
    box.append(p); return;
  }
  for (const it of d.invites) {
    const s = document.createElement("span");
    s.className = "invline";
    s.textContent = it.code;
    box.append(s);
  }
}
$("gen").addEventListener("click", async () => {
  const d = await api("/admin/api/invites", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ count: Number($("n").value) }),
  });
  const fresh = $("fresh");
  fresh.replaceChildren(...d.codes.map((c) => {
    const s = document.createElement("span");
    s.className = "invline";
    s.textContent = c;
    return s;
  }));
  loadInvites(); loadStats();
});
$("toggle").addEventListener("click", async () => {
  const d = await api("/admin/api/config", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ invite_required: !inviteRequired }),
  });
  inviteRequired = d.invite_required;
  loadStats(); loadInvites();
});
$("out").addEventListener("click", async () => {
  await fetch("/admin/api/logout", { method: "POST" });
  location.reload();
});
loadStats(); loadAccounts(); loadInvites();
</script>
</body>
</html>
"#;

// ---------- 路由 ----------

fn router(svc: Arc<Svc>) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/v1/register", post(register))
        .route("/v1/me", get(me))
        .route("/v1/backup", put(upload).get(download_latest))
        .route("/v1/backup/{version}", get(download_version))
        .route("/v1/versions", get(versions))
        .route("/v1/account", delete(unlink))
        .route("/admin", get(admin_page))
        .route("/admin/api/login", post(admin_login))
        .route("/admin/api/logout", post(admin_logout))
        .route("/admin/api/stats", get(admin_stats))
        .route("/admin/api/config", post(admin_config))
        .route("/admin/api/accounts", get(admin_accounts))
        .route("/admin/api/accounts/{id}", get(admin_account_detail).delete(admin_account_delete))
        .route("/admin/api/accounts/{id}/status", post(admin_account_status))
        .route("/admin/api/accounts/{id}/remark", post(admin_account_remark))
        .route("/admin/api/accounts/{id}/reset", post(admin_account_reset))
        .route("/admin/api/accounts/{id}/versions/{version}", get(admin_version_download))
        .route("/admin/api/invites", post(admin_invites).get(admin_invites))
        .layer(DefaultBodyLimit::max(MAX_BLOB + 4096))
        .with_state(svc)
}

// ---------- admin 子命令（SSH 上用） ----------

/// 返回进程退出码
fn admin_cmd(db: &Connection, cmd: &str, arg: Option<&str>) -> i32 {
    match (cmd, arg) {
        ("stats", _) => {
            let accounts: i64 = db.query_row("SELECT COUNT(*) FROM accounts", [], |r| r.get(0)).unwrap_or(0);
            let versions: i64 = db.query_row("SELECT COUNT(*) FROM versions", [], |r| r.get(0)).unwrap_or(0);
            let bytes: i64 = db
                .query_row("SELECT COALESCE(SUM(size), 0) FROM versions", [], |r| r.get(0))
                .unwrap_or(0);
            let invites_left: i64 = db
                .query_row("SELECT COUNT(*) FROM invites WHERE used_at IS NULL", [], |r| r.get(0))
                .unwrap_or(0);
            println!("账号 {accounts} 个，快照 {versions} 份，占用 {bytes} 字节，未用邀请码 {invites_left} 个");
            0
        }
        ("list", _) => {
            let mut stmt = db
                .prepare("SELECT id, status, created_at, last_upload_at, uploads, remark FROM accounts ORDER BY created_at")
                .unwrap();
            let rows: Vec<(String, String, i64, Option<i64>, i64, String)> = stmt
                .query_map([], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
                })
                .unwrap()
                .filter_map(Result::ok)
                .collect();
            for (id, status, created, last, uploads, remark) in rows {
                println!("{id}\t{status}\t创建于 {created}\t上次上传 {last:?}\t共 {uploads} 次\t备注 {remark}");
            }
            0
        }
        ("disable" | "enable", Some(id)) => {
            let target = if cmd == "disable" { "disabled" } else { "active" };
            let n = db
                .execute("UPDATE accounts SET status = ?2 WHERE id = ?1", rusqlite::params![id, target])
                .unwrap_or(0);
            println!("{id}: 更新 {n} 行，现在是 {target}");
            i32::from(n == 0)
        }
        ("delete", Some(id)) => {
            db.execute("DELETE FROM versions WHERE account_id = ?1", [id]).ok();
            let n = db.execute("DELETE FROM accounts WHERE id = ?1", [id]).unwrap_or(0);
            println!("{id}: 删除 {n} 个账号及其全部快照");
            i32::from(n == 0)
        }
        ("invite", count) => {
            let n: usize = count.and_then(|c| c.parse().ok()).unwrap_or(1).min(50);
            for _ in 0..n {
                let code = random_chars(10);
                db.execute(
                    "INSERT INTO invites(code, created_at) VALUES (?1, ?2)",
                    rusqlite::params![code, now()],
                )
                .ok();
                println!("{code}");
            }
            0
        }
        // 密码走 stdin，不进 shell 历史：`echo '密码' | mailhub-backupd admin-passwd superfly01`
        ("passwd", Some(username)) => {
            let mut password = String::new();
            if std::io::stdin().read_line(&mut password).is_err() {
                eprintln!("读取密码失败");
                return 2;
            }
            match set_admin_password(db, username, password.trim()) {
                Ok(()) => {
                    println!("管理员 {username} 的密码已设置");
                    0
                }
                Err(e) => {
                    eprintln!("{e}");
                    2
                }
            }
        }
        ("passwd", None) => {
            eprintln!("用法: admin-passwd <用户名>（密码从 stdin 读取）");
            1
        }
        _ => {
            eprintln!("未知命令。可用：admin-stats | admin-list | admin-disable <id> | admin-enable <id> | admin-delete <id> | admin-invite [数量] | admin-passwd <用户名>");
            1
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let db_path = std::env::var_os("MAILHUB_BACKUP_DB")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/srv/mailhub-backup/backup.db"));
    let db = open_db(&db_path).unwrap_or_else(|e| {
        eprintln!("打开数据库 {} 失败: {e}", db_path.display());
        std::process::exit(1);
    });

    let cmd = args.first().map(String::as_str).unwrap_or("serve");
    if cmd != "serve" {
        let name = cmd.strip_prefix("admin-").unwrap_or(cmd);
        let arg = args.get(1).map(String::as_str);
        std::process::exit(admin_cmd(&db, name, arg));
    }

    // 首次启动用 env 定初始开关，之后都以后台切换为准
    let env_invite = std::env::var("MAILHUB_BACKUP_INVITE_REQUIRED").is_ok_and(|v| v == "1");
    db.execute(
        "INSERT OR IGNORE INTO config(key, value) VALUES ('invite_required', ?1)",
        [if env_invite { "1" } else { "0" }],
    )
    .ok();

    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with_ansi(false)
        .init();
    let port: u16 = std::env::var("MAILHUB_BACKUP_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(9224);
    let svc = Arc::new(Svc {
        max_versions: std::env::var("MAILHUB_BACKUP_MAX_VERSIONS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(5),
        started: Instant::now(),
        db: Mutex::new(db),
        login_fails: Mutex::new(HashMap::new()),
    });
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    runtime.block_on(async move {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .unwrap_or_else(|e| {
                eprintln!("绑定 127.0.0.1:{port} 失败: {e}");
                std::process::exit(1);
            });
        tracing::info!(target: "mailhub_backupd", port, "mailhub-backupd 已启动");
        axum::serve(listener, router(svc)).await.unwrap();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use tower::ServiceExt;

    fn svc(invite_required: bool, invites: &[&str]) -> (Arc<Svc>, tempfile::TempDir) {
        let tmp = tempfile::tempdir().unwrap();
        let db = open_db(&tmp.path().join("backup.db")).unwrap();
        db.execute(
            "INSERT INTO config(key, value) VALUES ('invite_required', ?1)",
            [if invite_required { "1" } else { "0" }],
        )
        .unwrap();
        for code in invites {
            db.execute("INSERT INTO invites(code, created_at) VALUES (?1, 1)", [code]).unwrap();
        }
        (
            Arc::new(Svc {
                db: Mutex::new(db),
                max_versions: 3,
                started: Instant::now(),
                login_fails: Mutex::new(HashMap::new()),
            }),
            tmp,
        )
    }

    fn auth_header(id: &str, key: &str) -> (header::HeaderName, axum::http::HeaderValue) {
        (
            header::AUTHORIZATION,
            format!("Bearer {id}:{key}").parse().unwrap(),
        )
    }

    async fn call(app: Router, method: &str, uri: &str, auth: Vec<(header::HeaderName, axum::http::HeaderValue)>, body: Option<Vec<u8>>) -> Response {
        let mut builder = axum::http::Request::builder().method(method).uri(uri);
        for (name, value) in auth {
            builder = builder.header(name, value);
        }
        let req = match body {
            Some(b) => builder.body(axum::body::Body::from(b)).unwrap(),
            None => builder.body(axum::body::Body::empty()).unwrap(),
        };
        app.oneshot(req).await.unwrap()
    }

    async fn register_account(app: &Router) -> (String, String) {
        let resp = call(app.clone(), "POST", "/v1/register", vec![], None).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body: Value =
            serde_json::from_slice(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).unwrap();
        (body["account_id"].as_str().unwrap().into(), body["recovery_key"].as_str().unwrap().into())
    }

    #[tokio::test]
    async fn full_backup_lifecycle() {
        let (svc, _tmp) = svc(false, &[]);
        let app = router(Arc::clone(&svc));
        let (id, key) = register_account(&app).await;
        assert_eq!(id.len(), 12);
        assert_eq!(key.len(), 43);
        let auth = vec![auth_header(&id, &key)];

        // 凭证错误进不来
        let resp = call(app.clone(), "GET", "/v1/me", vec![auth_header(&id, "bad")], None).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        // 上传 → me → 下载最新
        let blob1 = [MAGIC.as_slice(), b"cipher-1".as_slice()].concat();
        let resp = call(app.clone(), "PUT", "/v1/backup?base=0", auth.clone(), Some(blob1.clone())).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = call(app.clone(), "GET", "/v1/me", auth.clone(), None).await;
        let body: Value =
            serde_json::from_slice(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).unwrap();
        assert_eq!(body["versions"], json!(1));
        assert_eq!(body["latest_version"], json!(1));
        assert_eq!(body["used_bytes"], json!(blob1.len() as i64));
        assert_eq!(body["uploads"], json!(1));

        // 多设备防覆盖：还是基于第 1 版（说明没见过第 2 版）再传 → 409，不许盖
        let blob2 = [MAGIC.as_slice(), b"cipher-2".as_slice()].concat();
        let resp = call(app.clone(), "PUT", "/v1/backup?base=0", auth.clone(), Some(blob2.clone())).await;
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        // 带上正确基线才能传
        let resp = call(app.clone(), "PUT", "/v1/backup?base=1", auth.clone(), Some(blob2.clone())).await;
        assert_eq!(resp.status(), StatusCode::OK);
        // 不带 base 参数的旧客户端照常工作（不做检查）
        let resp = call(app.clone(), "PUT", "/v1/backup", auth.clone(), Some(blob2.clone())).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = call(app.clone(), "GET", "/v1/backup", auth.clone(), None).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers().get("x-backup-version").unwrap(), "3");
        let downloaded = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        assert_eq!(&downloaded[..], &blob2[..]);

        // 版本保留数上限：max_versions=3，传到第 5 份后第 1、2 份被清掉
        call(app.clone(), "PUT", "/v1/backup", auth.clone(), Some([MAGIC.as_slice(), b"3".as_slice()].concat())).await;
        call(app.clone(), "PUT", "/v1/backup", auth.clone(), Some([MAGIC.as_slice(), b"4".as_slice()].concat())).await;
        let resp = call(app.clone(), "GET", "/v1/versions", auth.clone(), None).await;
        let body: Value =
            serde_json::from_slice(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).unwrap();
        let list = body.as_array().unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(list[0]["version"], json!(5));
        let resp = call(app.clone(), "GET", "/v1/backup/1", auth.clone(), None).await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);

        // prune：改密码场景，传完只剩最新一份
        let resp = call(app.clone(), "PUT", "/v1/backup?prune=1", auth.clone(), Some([MAGIC.as_slice(), b"5".as_slice()].concat())).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = call(app.clone(), "GET", "/v1/versions", auth.clone(), None).await;
        let body: Value =
            serde_json::from_slice(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).unwrap();
        assert_eq!(body.as_array().unwrap().len(), 1);
        assert_eq!(body[0]["version"], json!(6));

        // 指定版本下载 + 解绑后凭证立刻失效
        call(app.clone(), "PUT", "/v1/backup", auth.clone(), Some([MAGIC.as_slice(), b"6".as_slice()].concat())).await;
        let resp = call(app.clone(), "GET", "/v1/backup/7", auth.clone(), None).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = call(app.clone(), "DELETE", "/v1/account", auth, None).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = call(app.clone(), "GET", "/v1/me", vec![auth_header(&id, &key)], None).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn rejects_non_backup_and_oversize() {
        let (svc, _tmp) = svc(false, &[]);
        let app = router(Arc::clone(&svc));
        let (id, key) = register_account(&app).await;
        let auth = vec![auth_header(&id, &key)];

        // 不是备份文件（没有魔数）
        let resp = call(app.clone(), "PUT", "/v1/backup", auth.clone(), Some(b"hello world".to_vec())).await;
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);

        // 超过 2MB
        let big = vec![0x4du8; MAX_BLOB + 1];
        let resp = call(app.clone(), "PUT", "/v1/backup", auth, Some(big)).await;
        assert_eq!(resp.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }

    #[tokio::test]
    async fn invite_flow() {
        let (svc, _tmp) = svc(true, &["WELCOME"]);
        let app = router(Arc::clone(&svc));

        // 没带邀请码、带错邀请码都被拒；正确邀请码只能用一次
        let resp = call(app.clone(), "POST", "/v1/register", vec![], None).await;
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let resp = call(
            app.clone(),
            "POST",
            "/v1/register",
            vec![],
            Some(json!({ "invite": "nope" }).to_string().into_bytes()),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let resp = call(
            app.clone(),
            "POST",
            "/v1/register",
            vec![],
            Some(json!({ "invite": "WELCOME" }).to_string().into_bytes()),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = call(
            app,
            "POST",
            "/v1/register",
            vec![],
            Some(json!({ "invite": "WELCOME" }).to_string().into_bytes()),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[tokio::test]
    async fn admin_console_flow() {
        let (svc, _tmp) = svc(true, &[]);
        {
            let conn = svc.db.lock().unwrap();
            set_admin_password(&conn, "superfly01", "correct-horse-9").unwrap();
        }
        let app = router(Arc::clone(&svc));
        let cookie_h = |token: &str| vec![(header::COOKIE, format!("{ADMIN_COOKIE}={token}").parse().unwrap())];

        // 未登录：页面是登录页，API 一律 401
        let resp = call(app.clone(), "GET", "/admin", vec![], None).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        assert!(window_contains(&body, "登录"));
        let resp = call(app.clone(), "GET", "/admin/api/stats", vec![], None).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        // 密码错误 401，正确登录拿到 HttpOnly 会话 Cookie
        let wrong = json!({"username": "superfly01", "password": "nope"}).to_string().into_bytes();
        let resp = call(app.clone(), "POST", "/admin/api/login", vec![], Some(wrong)).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        let creds = json!({"username": "superfly01", "password": "correct-horse-9"}).to_string().into_bytes();
        let resp = call(app.clone(), "POST", "/admin/api/login", vec![], Some(creds)).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let cookie = resp.headers().get(header::SET_COOKIE).unwrap().to_str().unwrap().to_string();
        assert!(cookie.starts_with(ADMIN_COOKIE) && cookie.contains("HttpOnly"));
        let token: String = cookie.split(';').next().unwrap()[ADMIN_COOKIE.len() + 1..].into();
        let auth = cookie_h(&token);

        // 登录后：控制台页 + stats（带用户名）+ 生成邀请码 → 客户端凭码注册
        let resp = call(app.clone(), "GET", "/admin", auth.clone(), None).await;
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        assert!(window_contains(&body, "退出登录"));
        let resp = call(app.clone(), "GET", "/admin/api/stats", auth.clone(), None).await;
        let body: Value = serde_json::from_slice(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).unwrap();
        assert_eq!(body["username"], json!("superfly01"));
        let resp = call(
            app.clone(),
            "POST",
            "/admin/api/invites",
            auth.clone(),
            Some(json!({"count": 2}).to_string().into_bytes()),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body: Value = serde_json::from_slice(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).unwrap();
        let codes: Vec<&str> = body["codes"].as_array().unwrap().iter().map(|c| c.as_str().unwrap()).collect();
        assert_eq!(codes.len(), 2);

        let resp = call(
            app.clone(),
            "POST",
            "/v1/register",
            vec![],
            Some(json!({ "invite": codes[0] }).to_string().into_bytes()),
        )
        .await;
        let body: Value = serde_json::from_slice(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).unwrap();
        let (id, key) = (body["account_id"].as_str().unwrap().to_string(), body["recovery_key"].as_str().unwrap().to_string());
        let client_auth = vec![auth_header(&id, &key)];
        let resp = call(app.clone(), "GET", "/v1/me", client_auth.clone(), None).await;
        assert_eq!(resp.status(), StatusCode::OK);

        // 停用 → 客户端 403；启用恢复；删除后凭证作废
        let resp = call(
            app.clone(),
            "POST",
            format!("/admin/api/accounts/{id}/status").as_str(),
            auth.clone(),
            Some(json!({"status": "disabled"}).to_string().into_bytes()),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = call(app.clone(), "GET", "/v1/me", client_auth.clone(), None).await;
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        let resp = call(
            app.clone(),
            "POST",
            format!("/admin/api/accounts/{id}/status").as_str(),
            auth.clone(),
            Some(json!({"status": "active"}).to_string().into_bytes()),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = call(app.clone(), "GET", "/v1/me", client_auth.clone(), None).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = call(app.clone(), "DELETE", format!("/admin/api/accounts/{id}").as_str(), auth.clone(), None).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = call(app.clone(), "GET", "/v1/me", client_auth, None).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

        // 登出后会话立刻失效
        let resp = call(app.clone(), "POST", "/admin/api/logout", auth, None).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = call(app.clone(), "GET", "/admin/api/stats", cookie_h(&token), None).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn admin_login_lockout() {
        let (svc, _tmp) = svc(false, &[]);
        {
            let conn = svc.db.lock().unwrap();
            set_admin_password(&conn, "superfly01", "correct-horse-9").unwrap();
        }
        let app = router(Arc::clone(&svc));
        let attempt = |app: &Router, pw: &str| {
            call(
                app.clone(),
                "POST",
                "/admin/api/login",
                vec![],
                Some(json!({"username": "superfly01", "password": pw}).to_string().into_bytes()),
            )
        };
        // 连续错 10 次 → 锁定，正确密码也进不来（429）
        for _ in 0..10 {
            assert_eq!(attempt(&app, "bad").await.status(), StatusCode::UNAUTHORIZED);
        }
        let resp = attempt(&app, "correct-horse-9").await;
        assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn admin_ops_reset_toggle_detail() {
        let (svc, _tmp) = svc(false, &[]);
        {
            let conn = svc.db.lock().unwrap();
            set_admin_password(&conn, "superfly01", "correct-horse-9").unwrap();
        }
        let app = router(Arc::clone(&svc));
        let cookie_h = |token: &str| vec![(header::COOKIE, format!("{ADMIN_COOKIE}={token}").parse().unwrap())];

        // 宽松注册：不带邀请码直接成功
        let (id, key) = register_account(&app).await;
        let client_auth = vec![auth_header(&id, &key)];
        let blob1 = [MAGIC.as_slice(), b"cipher-1".as_slice()].concat();
        let resp = call(app.clone(), "PUT", "/v1/backup?base=0", client_auth.clone(), Some(blob1.clone())).await;
        assert_eq!(resp.status(), StatusCode::OK);

        let creds = json!({"username": "superfly01", "password": "correct-horse-9"}).to_string().into_bytes();
        let resp = call(app.clone(), "POST", "/admin/api/login", vec![], Some(creds)).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let cookie = resp.headers().get(header::SET_COOKIE).unwrap().to_str().unwrap().to_string();
        let token: String = cookie.split(';').next().unwrap()[ADMIN_COOKIE.len() + 1..].into();
        let auth = cookie_h(&token);
        async fn admin_post(
            app: &Router,
            auth: &[(header::HeaderName, axum::http::HeaderValue)],
            path: &str,
            body: Value,
        ) -> Response {
            call(app.clone(), "POST", path, auth.to_vec(), Some(body.to_string().into_bytes())).await
        }

        // 备注 + 档案：能看到 remark 和版本清单
        let resp = admin_post(&app, &auth, &format!("/admin/api/accounts/{id}/remark"), json!({"remark": "superfly01@foxmail.com 主力机"})).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = call(app.clone(), "GET", &format!("/admin/api/accounts/{id}"), auth.clone(), None).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body: Value = serde_json::from_slice(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).unwrap();
        assert_eq!(body["remark"], json!("superfly01@foxmail.com 主力机"));
        assert_eq!(body["versions"].as_array().unwrap().len(), 1);
        assert_eq!(body["versions"][0]["version"], json!(1));

        // 下载密文：latest 和指定版本都是原样密文
        for v in ["latest", "1"] {
            let resp = call(app.clone(), "GET", &format!("/admin/api/accounts/{id}/versions/{v}"), auth.clone(), None).await;
            assert_eq!(resp.status(), StatusCode::OK);
            let body = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
            assert_eq!(&body[..], &blob1[..]);
        }

        // 重置：旧恢复密钥作废，新密钥可用，云端版本清空
        let resp = admin_post(&app, &auth, &format!("/admin/api/accounts/{id}/reset"), json!({})).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body: Value = serde_json::from_slice(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).unwrap();
        let new_key = body["recovery_key"].as_str().unwrap().to_string();
        let resp = call(app.clone(), "GET", "/v1/me", client_auth.clone(), None).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        let resp = call(app.clone(), "GET", "/v1/me", vec![auth_header(&id, &new_key)], None).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body: Value = serde_json::from_slice(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).unwrap();
        assert_eq!(body["versions"], json!(0));
        assert_eq!(body["latest_version"], json!(0));

        // 运行时开关：打开后注册要邀请码，再关掉恢复宽松
        let resp = admin_post(&app, &auth, "/admin/api/config", json!({"invite_required": true})).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = call(app.clone(), "POST", "/v1/register", vec![], None).await;
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let resp = admin_post(&app, &auth, "/admin/api/invites", json!({"count": 1})).await;
        let body: Value = serde_json::from_slice(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).unwrap();
        let code = body["codes"][0].as_str().unwrap().to_string();
        let resp = call(
            app.clone(),
            "POST",
            "/v1/register",
            vec![],
            Some(json!({ "invite": code }).to_string().into_bytes()),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = admin_post(&app, &auth, "/admin/api/config", json!({"invite_required": false})).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = call(app.clone(), "POST", "/v1/register", vec![], None).await;
        assert_eq!(resp.status(), StatusCode::OK);

        // 换管理员密码后旧会话作废
        {
            let conn = svc.db.lock().unwrap();
            set_admin_password(&conn, "superfly01", "another-pass-2").unwrap();
        }
        let resp = call(app.clone(), "GET", "/admin/api/stats", auth.clone(), None).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[test]
    fn admin_password_rules() {
        let tmp = tempfile::tempdir().unwrap();
        let db = open_db(&tmp.path().join("t.db")).unwrap();
        assert!(set_admin_password(&db, "", "longenough1").is_err());
        assert!(set_admin_password(&db, "admin", "short").is_err());
        assert!(set_admin_password(&db, "admin", "longenough1").is_ok());
        // 覆盖设置同一用户名不报错，旧密码失效
        assert!(set_admin_password(&db, "admin", "longenough2").is_ok());
        let hash: String = db.query_row("SELECT pass_hash FROM admins WHERE username='admin'", [], |r| r.get(0)).unwrap();
        assert!(bcrypt::verify("longenough2", &hash).unwrap());
        assert!(!bcrypt::verify("longenough1", &hash).unwrap());
    }

    fn window_contains(body: &[u8], needle: &str) -> bool {
        String::from_utf8_lossy(body).contains(needle)
    }

    #[test]
    fn base64url_shape() {
        assert_eq!(base64url(&[]), "");
        assert_eq!(base64url(b"f"), "Zg");
        assert_eq!(base64url(b"fo"), "Zm8");
        assert_eq!(base64url(b"foo"), "Zm9v");
        let k = random_key();
        assert_eq!(k.len(), 43);
        assert!(!k.contains('+') && !k.contains('/') && !k.contains('='));
    }

    #[test]
    fn key_hash_stable() {
        assert_eq!(sha256_hex("abc"), sha256_hex("abc"));
        assert_ne!(sha256_hex("abc"), sha256_hex("abd"));
        assert_eq!(sha256_hex("abc").len(), 64);
        assert!(hash_eq(&sha256_hex("x"), &sha256_hex("x")));
        assert!(!hash_eq(&sha256_hex("x"), &sha256_hex("y")));
    }
}
