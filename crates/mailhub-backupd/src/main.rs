//! MailHub 在线备份服务端。零知识设计：客户端加密后才上传，这里只存 `MAILHUBBK1`
//! 开头的密文，数据库里没有任何明文敏感信息，也没有邮箱、手机号这类个人资料。
//!
//! 部署形态：只听 `127.0.0.1`，TLS 终结和限流都由 nginx 负责。
//! 管理有两条路：`/admin` 网页后台（管理员账号 + 会话），SSH 子命令
//! （`mailhub-backupd admin-stats` 等，管理员密码也在这里设：`admin-passwd`）。
//!
//! 账号体系：用户在客户端用「用户名 + 密码」注册登录，多台设备登录同一账号即多端同步。
//! 密码从不出设备：客户端把密码做 PBKDF2 得到 auth_key 传上来，服务器只存
//! auth_key 的哈希（verifier）；加密用 password 直接做（blob 自带盐），服务器见不到。
//! 登录换出 30 天有效期的会话令牌，之后每个请求带 Bearer 令牌。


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
        Self::new(StatusCode::UNAUTHORIZED, "auth", "用户名或密码不对，或者登录已过期")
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
    // 旧版「备份 ID + 恢复密钥」体系的表直接清掉：账号体系换成了用户名+密码，
    // 旧槽位和数据全部作废（用户已确认）。users 里的 id 顶替原来的备份 ID。
    let legacy: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'accounts'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if legacy > 0 {
        conn.execute_batch("DROP TABLE IF EXISTS versions; DROP TABLE IF EXISTS accounts;")?;
        tracing::info!(target: "mailhub_backupd", "dropped legacy recovery-key accounts and all blobs");
    }
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         CREATE TABLE IF NOT EXISTS users(
           id             TEXT PRIMARY KEY,
           username       TEXT NOT NULL UNIQUE,
           salt           TEXT NOT NULL,
           kdf_iters      INTEGER NOT NULL,
           verifier       TEXT NOT NULL,
           status         TEXT NOT NULL DEFAULT 'active',
           created_at     INTEGER NOT NULL,
           last_upload_at INTEGER,
           uploads        INTEGER NOT NULL DEFAULT 0,
           remark         TEXT NOT NULL DEFAULT ''
         );
         CREATE TABLE IF NOT EXISTS sessions(
           token_hash TEXT PRIMARY KEY,
           user_id    TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
           created_at INTEGER NOT NULL,
           expires_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS versions(
           user_id     TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
           version     INTEGER NOT NULL,
           size        INTEGER NOT NULL,
           uploaded_at INTEGER NOT NULL,
           blob        BLOB NOT NULL,
           PRIMARY KEY(user_id, version)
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
    Ok(conn)
}

// ---------- 鉴权 ----------

/// 用户会话有效期。邮箱客户端是日常工具，30 天免登录；
/// 改密码会吊销其它设备的会话
const USER_SESSION_TTL: i64 = 30 * 24 * 3600;

/// `Authorization: Bearer <会话令牌>`。令牌是注册/登录时发的，服务器只存哈希
fn authorize(svc: &Svc, headers: &axum::http::HeaderMap) -> ApiResult<String> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("")
        .trim()
        .to_string();
    if token.is_empty() || token.contains(':') {
        // 带冒号的是旧版「备份ID:恢复密钥」格式，直接按无效处理
        return Err(ApiError::auth());
    }
    let conn = svc.db.lock().unwrap();
    let ts = now();
    conn.execute("DELETE FROM sessions WHERE expires_at <= ?1", [ts]).ok();
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT u.id, u.status FROM sessions s JOIN users u ON u.id = s.user_id
             WHERE s.token_hash = ?1 AND s.expires_at > ?2",
            rusqlite::params![sha256_hex(&token), ts],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok();
    let Some((user_id, status)) = row else {
        return Err(ApiError::auth());
    };
    if status != "active" {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "disabled",
            "这个账号已被停用，请联系管理员",
        ));
    }
    Ok(user_id)
}

/// 发一个会话令牌：返回令牌本体，库里只落哈希
fn issue_session(conn: &Connection, user_id: &str) -> String {
    let token = random_key();
    let ts = now();
    conn.execute("DELETE FROM sessions WHERE expires_at <= ?1", [ts]).ok();
    conn.execute(
        "INSERT INTO sessions(token_hash, user_id, created_at, expires_at) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![sha256_hex(&token), user_id, ts, ts + USER_SESSION_TTL],
    )
    .ok();
    token
}

/// 用户名规则：2–32 字符，字母数字加 . _ - @（允许用邮箱当用户名），不收空白
fn check_username(username: &str) -> ApiResult<String> {
    let name = username.trim();
    let ok_len = (2..=32).contains(&name.chars().count());
    let ok_chars = !name.is_empty()
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '@'));
    if !ok_len || !ok_chars {
        return Err(ApiError::config("用户名要 2–32 位，只能用字母、数字和 . _ - @"));
    }
    Ok(name.to_string())
}

fn check_kdf_params(salt: &str, iters: i64, auth_key: &str) -> ApiResult<()> {
    let salt_ok = salt.len() == 32 && salt.chars().all(|c| c.is_ascii_hexdigit());
    if !salt_ok {
        return Err(ApiError::config("盐值不合法"));
    }
    if !(50_000..=2_000_000).contains(&iters) {
        return Err(ApiError::config("KDF 迭代次数不在允许范围内"));
    }
    if auth_key.len() != 64 || !auth_key.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(ApiError::config("auth_key 格式不合法"));
    }
    Ok(())
}

// ---------- 接口 ----------

async fn health(State(s): S) -> Json<Value> {
    let conn = s.db.lock().unwrap();
    let accounts: i64 = conn
        .query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))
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

/// 注册：客户端本地生成盐和 auth_key（PBKDF2(密码, 盐)），服务器只存 auth_key 的哈希。
/// 帐号满了或需要邀请码时拒绝。
async fn register(State(s): S, body: Bytes) -> ApiResult<Json<Value>> {
    let payload: Value = if body.is_empty() {
        Value::Null
    } else {
        parse_json(&body)?
    };
    let invite = payload["invite"].as_str().map(str::to_string);
    let username = check_username(payload["username"].as_str().unwrap_or(""))?;
    let salt = payload["salt"].as_str().unwrap_or("").to_string();
    let kdf_iters = payload["kdf_iters"].as_i64().unwrap_or(0);
    let auth_key = payload["auth_key"].as_str().unwrap_or("").to_string();
    check_kdf_params(&salt, kdf_iters, &auth_key)?;

    let conn = s.db.lock().unwrap();
    let users: i64 = conn
        .query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))
        .unwrap_or(0);
    if users >= MAX_ACCOUNTS {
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
    let id = random_chars(12);
    conn.execute(
        "INSERT INTO users(id, username, salt, kdf_iters, verifier, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        rusqlite::params![id, username, salt, kdf_iters, sha256_hex(&auth_key), now()],
    )
    .map_err(|e| {
        if e.to_string().contains("UNIQUE") {
            ApiError::config("这个用户名已经被注册了")
        } else {
            ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "db", format!("写入失败: {e}"))
        }
    })?;
    let token = issue_session(&conn, &id);
    tracing::info!(target: "mailhub_backupd", "new user registered");
    Ok(Json(json!({
        "token": token,
        "user_id": id,
        "username": username,
        "expires_in": USER_SESSION_TTL,
        "max_versions": s.max_versions,
    })))
}

/// 登录第一步：按用户名取盐和迭代次数（客户端本地派生 auth_key 用）。
/// 不存在的用户名返回同样的 404，不区分「没注册」和「密码错」，防枚举。
async fn login_params(State(s): S, RawQuery(query): RawQuery) -> ApiResult<Json<Value>> {
    let name = query
        .as_deref()
        .unwrap_or("")
        .split('&')
        .find_map(|p| p.strip_prefix("username="))
        .map(|v| v.to_string())
        .unwrap_or_default();
    if name.is_empty() {
        return Err(ApiError::gone("参数缺失"));
    }
    let conn = s.db.lock().unwrap();
    let row: Option<(String, i64)> = conn
        .query_row(
            "SELECT salt, kdf_iters FROM users WHERE username = ?1",
            [name],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .ok();
    let Some((salt, iters)) = row else {
        return Err(ApiError::gone("参数缺失"));
    };
    Ok(Json(json!({ "salt": salt, "kdf_iters": iters })))
}

/// 登录：auth_key 对上 verifier 就发会话令牌。连续失败按用户名锁定
async fn login(State(s): S, body: Bytes) -> ApiResult<Json<Value>> {
    let payload = parse_json(&body)?;
    let username = check_username(payload["username"].as_str().unwrap_or(""))?;
    let auth_key = payload["auth_key"].as_str().unwrap_or("").to_string();
    if auth_key.len() != 64 {
        return Err(ApiError::auth());
    }

    // 连续失败锁 10 分钟；锁持有期间不做任何数据库校验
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
        let conn = s.db.lock().unwrap();
        let row: Option<(String, String, String)> = conn
            .query_row(
                "SELECT id, verifier, status FROM users WHERE username = ?1",
                [&username],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .ok();
        let ok = matches!(&row, Some((_, v, _)) if hash_eq(v, &sha256_hex(&auth_key)));
        if !ok {
            entry.fails += 1;
            if entry.fails >= 10 {
                entry.locked_until = Some(Instant::now() + Duration::from_secs(600));
                entry.fails = 0;
            }
            return Err(ApiError::auth());
        }
        fails.remove(&username);
        let (user_id, _, status) = row.unwrap();
        if status != "active" {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "disabled",
                "这个账号已被停用，请联系管理员",
            ));
        }
        let token = issue_session(&conn, &user_id);
        tracing::info!(target: "mailhub_backupd", user = %username, "login");
        Ok(Json(json!({
            "token": token,
            "user_id": user_id,
            "username": username,
            "expires_in": USER_SESSION_TTL,
            "max_versions": s.max_versions,
        })))
    }
}

/// 登出：吊销当前会话
async fn logout(State(s): S, headers: axum::http::HeaderMap) -> ApiResult<Json<Value>> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("")
        .trim()
        .to_string();
    if !token.is_empty() {
        let conn = s.db.lock().unwrap();
        conn.execute("DELETE FROM sessions WHERE token_hash = ?1", [sha256_hex(&token)]).ok();
    }
    Ok(Json(json!({ "ok": true })))
}

/// 改密码的第二步：新 blob 已经传上来了，这里换掉凭证（新盐 + 新 verifier）。
/// 其它设备的会话全部吊销——它们存的是旧密码，必须重新登录。
async fn passwd(State(s): S, headers: axum::http::HeaderMap, body: Bytes) -> ApiResult<Json<Value>> {
    let user_id = authorize(&s, &headers)?;
    let payload = parse_json(&body)?;
    let salt = payload["salt"].as_str().unwrap_or("").to_string();
    let kdf_iters = payload["kdf_iters"].as_i64().unwrap_or(0);
    let auth_key = payload["auth_key"].as_str().unwrap_or("").to_string();
    check_kdf_params(&salt, kdf_iters, &auth_key)?;
    let conn = s.db.lock().unwrap();
    conn.execute(
        "UPDATE users SET salt = ?2, kdf_iters = ?3, verifier = ?4 WHERE id = ?1",
        rusqlite::params![user_id, salt, kdf_iters, sha256_hex(&auth_key)],
    )
    .map_err(db_err)?;
    conn.execute(
        "DELETE FROM sessions WHERE user_id = ?1 AND token_hash != ?2",
        rusqlite::params![user_id, sha256_hex(current_token(&headers))],
    )
    .ok();
    tracing::info!(target: "mailhub_backupd", user = %user_id, "password changed");
    Ok(Json(json!({ "ok": true })))
}

fn current_token(headers: &axum::http::HeaderMap) -> &str {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("")
        .trim()
}

async fn me(State(s): S, headers: axum::http::HeaderMap) -> ApiResult<Json<Value>> {
    let id = authorize(&s, &headers)?;
    let conn = s.db.lock().unwrap();
    let row: (String, i64, Option<i64>, i64) = conn
        .query_row(
            "SELECT username, created_at, last_upload_at, uploads FROM users WHERE id = ?1",
            [&id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .map_err(|_| ApiError::auth())?;
    let (versions, bytes, latest): (i64, i64, i64) = conn
        .query_row(
            "SELECT COUNT(*), COALESCE(SUM(size), 0), COALESCE(MAX(version), 0) FROM versions WHERE user_id = ?1",
            [&id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap_or((0, 0, 0));
    Ok(Json(json!({
        "account_id": id,
        "username": row.0,
        "created_at": row.1,
        "last_upload_at": row.2,
        "uploads": row.3,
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
            "SELECT COALESCE(MAX(version), 0) FROM versions WHERE user_id = ?1",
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
        "INSERT INTO versions(user_id, version, size, uploaded_at, blob) VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![id, next, size, ts, &blob[..]],
    )
    .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "db", format!("写入失败: {e}")))?;
    if prune {
        conn.execute(
            "DELETE FROM versions WHERE user_id = ?1 AND version < ?2",
            rusqlite::params![id, next],
        )
        .ok();
    } else {
        // 只留最近 N 份，老的顺手删掉
        conn.execute(
            "DELETE FROM versions WHERE user_id = ?1 AND version <= ?2 - ?3",
            rusqlite::params![id, next, s.max_versions],
        )
        .ok();
    }
    conn.execute(
        "UPDATE users SET last_upload_at = ?2, uploads = uploads + 1 WHERE id = ?1",
        rusqlite::params![id, ts],
    )
    .ok();
    tracing::info!(target: "mailhub_backupd", user = %id, size, version = next, "uploaded");
    Ok(Json(json!({ "version": next, "size": size, "max_versions": s.max_versions })))
}

async fn versions(State(s): S, headers: axum::http::HeaderMap) -> ApiResult<Json<Value>> {
    let id = authorize(&s, &headers)?;
    let conn = s.db.lock().unwrap();
    let mut stmt = conn
        .prepare("SELECT version, size, uploaded_at FROM versions WHERE user_id = ?1 ORDER BY version DESC")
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
            "SELECT version, blob FROM versions WHERE user_id = ?1 ORDER BY version DESC LIMIT 1",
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
            "SELECT version, blob FROM versions WHERE user_id = ?1 AND version = ?2",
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

/// 注销：删光这个账号的全部数据（版本由外键级联清理），当前会话一并失效
async fn unlink(State(s): S, headers: axum::http::HeaderMap) -> ApiResult<Json<Value>> {
    let id = authorize(&s, &headers)?;
    let conn = s.db.lock().unwrap();
    conn.execute("DELETE FROM versions WHERE user_id = ?1", [&id]).ok();
    conn.execute("DELETE FROM users WHERE id = ?1", [&id]).ok();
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

// ---------- 发布信息（/docs 页的版本、SHA-256 与历史版本表） ----------
// 版本号和哈希以前写死在页面源码里，发版忘了改就和清单脱节（0.5.4 测试报告 P0-1）。
// 现在页面占位符 <!-- RELEASE_INFO --> 在每次请求时生成：读 /downloads/ 下的
// latest.json（发版脚本产出）和 versions.json（发版脚本从 0.5.4 起逐版维护）。

/// 下载清单目录：/downloads/ 的静态文件根，latest.json、versions.json 都在这里
fn downloads_dir() -> PathBuf {
    std::env::var("MAILHUB_DOWNLOADS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/srv/mailhub-downloads"))
}

fn read_json_file(path: &std::path::Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn file_mtime(path: &std::path::Path) -> Option<u64> {
    std::fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// 当前发布信息：(版本, 安装包完整地址, SHA-256)。清单缺字段或读不到时返回 None
fn current_release() -> Option<(String, String, String)> {
    let m = read_json_file(&downloads_dir().join("latest.json"))?;
    let p = m["platforms"]["windows-x86_64"].as_object()?;
    Some((
        m["version"].as_str()?.to_string(),
        p["url"].as_str()?.to_string(),
        p["sha256"].as_str()?.to_string(),
    ))
}

/// 历史版本表行：versions.json 从 0.5.4 起逐版登记，新版本排在前面
fn history_rows() -> String {
    let bad = "<tr><td colspan=\"3\">历史版本清单（versions.json）暂不可读，核对以 latest.json 为准</td></tr>";
    let Some(v) = read_json_file(&downloads_dir().join("versions.json")) else {
        return bad.to_string();
    };
    let Some(items) = v["versions"].as_array() else {
        return bad.to_string();
    };
    let mut rows = String::new();
    for item in items.iter().rev() {
        let version = item["version"].as_str().unwrap_or("?");
        let date = item["pub_date"].as_str().unwrap_or("").get(..10).unwrap_or("").to_string();
        let p = &item["platforms"]["windows-x86_64"];
        let url = p["url"].as_str().unwrap_or("#");
        let sha = p["sha256"].as_str().unwrap_or("");
        let short = if sha.len() > 20 { &sha[..20] } else { sha };
        rows.push_str(&format!(
            "<tr><td><a href=\"{0}\">v{1}</a></td><td>{2}</td><td><code title=\"{3}\">{4}&#8230;</code>（<a href=\"{0}.sha256\">.sha256</a>）</td></tr>\n",
            html_escape(url),
            html_escape(version),
            html_escape(&date),
            sha,
            short,
        ));
    }
    rows
}

/// /docs 页「安装与从零接入」下方的发布信息块：当前版本、双源校验口径、历史版本表
fn release_info_html() -> String {
    let head = match current_release() {
        Some((version, url, sha)) => {
            let setup = url.rsplit('/').next().unwrap_or("setup.exe");
            let tag_url = format!("https://github.com/superfly1985/MailHub/releases/tag/v{version}");
            format!(
                "<ul>\n\
                 <li>主下载清单：<a href=\"/downloads/latest.json\">latest.json</a>（本页发布信息实时读它，页面与清单不会脱节）</li>\n\
                 <li>历史版本与逐版本 SHA-256：<a href=\"/downloads/versions.json\">versions.json</a>（从 0.5.4 起逐版登记）</li>\n\
                 <li>最新版本 <b>v{0}</b>，安装包 <a href=\"{1}\">{2}</a></li>\n\
                 <li>安装包 SHA-256：<code>{3}</code>（主站同目录另有独立校验文件 <a href=\"{1}.sha256\">{2}.sha256</a>）</li>\n\
                 <li>GitHub 兜底源：<a href=\"{4}\">Release v{0}</a>（部分网络访问不了 GitHub，校验不依赖它）</li>\n\
                 </ul>\n",
                html_escape(&version),
                html_escape(&url),
                html_escape(setup),
                sha,
                html_escape(&tag_url),
            )
        }
        None => "<ul>\n<li>暂时读不到发布清单，版本和 SHA-256 以 <a href=\"/downloads/latest.json\">latest.json</a> 为准</li>\n</ul>\n".to_string(),
    };
    let history = format!(
        "<h3>历史版本</h3>\n<table>\n<tr><th>版本</th><th>发布日期</th><th>安装包 SHA-256</th></tr>\n{}</table>\n",
        history_rows()
    );
    head + &history
}

/// ETag / Last-Modified / Cache-Control：之前文档页没有这些头，中间缓存无法判断新旧
/// （latest.json 有、文档页没有）。ETag 取响应体哈希，If-None-Match 命中回 304，
/// Cache-Control: no-cache 让缓存每次回源校验而不是自作主张续命。
fn etagged_response(
    req_headers: &axum::http::HeaderMap,
    content_type: &'static str,
    body: String,
    last_modified: Option<u64>,
) -> Response {
    let etag = format!("\"{}\"", &sha256_hex(&body)[..16]);
    let hit = req_headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.contains(&etag))
        .unwrap_or(false);
    let mut resp = if hit {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        let mut r = (StatusCode::OK, body).into_response();
        r.headers_mut().insert(header::CONTENT_TYPE, content_type.parse().unwrap());
        r
    };
    resp.headers_mut().insert(header::ETAG, etag.parse().unwrap());
    resp.headers_mut().insert(header::CACHE_CONTROL, "no-cache".parse().unwrap());
    if let Some(ts) = last_modified {
        resp.headers_mut().insert(header::LAST_MODIFIED, http_date(ts).parse().unwrap());
    }
    resp
}

/// RFC 7231 GMT 日期串（"Sat, 27 Dec 2026 05:16:00 GMT"），不引新依赖
fn http_date(unix: u64) -> String {
    const WEEKDAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"]; // 1970-01-01 是周四
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let days = (unix / 86_400) as i64;
    let rem = unix % 86_400;
    // civil_from_days：UNIX 天数 → 年月日（Howard Hinnant 算法）
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { yoe + era * 400 + 1 } else { yoe + era * 400 };
    format!(
        "{}, {:02} {} {} {:02}:{:02}:{:02} GMT",
        WEEKDAYS[(days % 7) as usize],
        d,
        MONTHS[(m - 1) as usize],
        y,
        rem / 3_600,
        rem % 3_600 / 60,
        rem % 60
    )
}

/// GET /：产品主页。静态页（版本号由浏览器端 fetch latest.json 填充）
async fn home_page(req_headers: axum::http::HeaderMap) -> Response {
    etagged_response(&req_headers, "text/html; charset=utf-8", HOME_HTML.to_string(), None)
}

/// GET /docs：公开的 MCP 使用文档，给 AI 助手抓取用，不需要登录。
/// 发布信息块按请求实时生成；Last-Modified 取 latest.json 的修改时间。
/// Content-Type 用 application/xhtml+xml 而不是 text/html：网关 nginx 会无条件给
/// text/html 注入维护探活脚本（sub_filter），一注入就剥 ETag/Last-Modified、
/// 改成 chunked，条件缓存（304）就失效了；XHTML 不在其注入类型里（模板已按
/// XHTML 自闭合空元素），浏览器和 AI 读取都不受影响。
async fn docs_page(req_headers: axum::http::HeaderMap) -> Response {
    let body = DOCS_HTML.replace("<!-- RELEASE_INFO -->", &release_info_html());
    let lm = file_mtime(&downloads_dir().join("latest.json"));
    etagged_response(&req_headers, "application/xhtml+xml; charset=utf-8", body, lm)
}

/// GET /docs.md：同一份文档的原始 Markdown（编译期直接内嵌仓库 docs/MCP.md），
/// 给 AI 助手直读，也保证网页和仓库文档至少有一边永远同源。
async fn docs_markdown(req_headers: axum::http::HeaderMap) -> Response {
    let lm = std::env::current_exe().ok().and_then(|p| file_mtime(&p));
    etagged_response(&req_headers, "text/markdown; charset=utf-8", DOCS_MD.to_string(), lm)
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
    let accounts: i64 = conn.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0)).unwrap_or(0);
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
            "SELECT a.id, a.username, a.status, a.created_at, a.last_upload_at, a.uploads, a.remark,
                    COUNT(v.version), COALESCE(SUM(v.size), 0)
             FROM users a LEFT JOIN versions v ON v.user_id = a.id
             GROUP BY a.id ORDER BY a.created_at DESC",
        )
        .map_err(db_err)?;
    let rows: Vec<Value> = stmt
        .query_map([], |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "username": r.get::<_, String>(1)?,
                "status": r.get::<_, String>(2)?,
                "created_at": r.get::<_, i64>(3)?,
                "last_upload_at": r.get::<_, Option<i64>>(4)?,
                "uploads": r.get::<_, i64>(5)?,
                "remark": r.get::<_, String>(6)?,
                "versions": r.get::<_, i64>(7)?,
                "bytes": r.get::<_, i64>(8)?,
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
        .execute("UPDATE users SET status = ?2 WHERE id = ?1", rusqlite::params![id, status])
        .map_err(db_err)?;
    if n == 0 {
        return Err(ApiError::gone("没有这个账号"));
    }
    tracing::info!(target: "mailhub_backupd", user = %id, status, "admin set status");
    Ok(Json(json!({ "ok": true, "status": status })))
}

async fn admin_account_delete(
    State(s): S,
    headers: axum::http::HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> ApiResult<Json<Value>> {
    require_admin(&s, &headers)?;
    let conn = s.db.lock().unwrap();
    conn.execute("DELETE FROM versions WHERE user_id = ?1", [&id]).map_err(db_err)?;
    conn.execute("DELETE FROM sessions WHERE user_id = ?1", [&id]).ok();
    let n = conn.execute("DELETE FROM users WHERE id = ?1", [&id]).map_err(db_err)?;
    if n == 0 {
        return Err(ApiError::gone("没有这个账号"));
    }
    tracing::info!(target: "mailhub_backupd", user = %id, "admin deleted account");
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
    let row: (String, String, i64, Option<i64>, i64, String) = conn
        .query_row(
            "SELECT username, status, created_at, last_upload_at, uploads, remark FROM users WHERE id = ?1",
            [&id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )
        .map_err(|_| ApiError::gone("没有这个账号"))?;
    let mut stmt = conn
        .prepare("SELECT version, size, uploaded_at FROM versions WHERE user_id = ?1 ORDER BY version DESC")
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
        "username": row.0,
        "status": row.1,
        "created_at": row.2,
        "last_upload_at": row.3,
        "uploads": row.4,
        "remark": row.5,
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
        .execute("UPDATE users SET remark = ?2 WHERE id = ?1", rusqlite::params![id, remark])
        .map_err(db_err)?;
    if n == 0 {
        return Err(ApiError::gone("没有这个账号"));
    }
    Ok(Json(json!({ "ok": true, "remark": remark })))
}

/// POST /admin/api/accounts/{id}/reset：清空云端版本 + 吊销全部会话。
/// 用于「让设备从头重传」或密码丢失善后（删号重注册是另一条路，走删除）。
/// 旧密文没有用户密码本来也解不开，清掉省空间；设备下次上传会带全新内容。
async fn admin_account_reset(
    State(s): S,
    headers: axum::http::HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> ApiResult<Json<Value>> {
    require_admin(&s, &headers)?;
    let conn = s.db.lock().unwrap();
    let n = conn
        .execute(
            "UPDATE users SET last_upload_at = NULL, uploads = 0 WHERE id = ?1",
            [&id],
        )
        .map_err(db_err)?;
    if n == 0 {
        return Err(ApiError::gone("没有这个账号"));
    }
    conn.execute("DELETE FROM versions WHERE user_id = ?1", [&id]).map_err(db_err)?;
    conn.execute("DELETE FROM sessions WHERE user_id = ?1", [&id]).ok();
    tracing::info!(target: "mailhub_backupd", user = %id, "admin reset cloud data");
    Ok(Json(json!({ "ok": true })))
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
            "SELECT version, blob FROM versions WHERE user_id = ?1 ORDER BY version DESC LIMIT 1",
            [&id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|_| ApiError::gone("这个账号还没有云端版本"))?
    } else {
        let v: i64 = version.parse().map_err(|_| ApiError::config("版本号不合法"))?;
        conn.query_row(
            "SELECT version, blob FROM versions WHERE user_id = ?1 AND version = ?2",
            rusqlite::params![id, v],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|_| ApiError::gone("没有这个版本"))?
    };
    Ok(blob_response(ver, blob))
}

/// 页面是静态壳，数据全部走 /admin/api/*；不引外部资源，管理员页面也要能离线打开
const ADMIN_LOGIN_HTML: &str = r#"<!DOCTYPE html>
<html lang="zh-CN" xmlns="http://www.w3.org/1999/xhtml">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>MailHub 备份管理后台</title>
<style>
:root { color-scheme: light; }
* { box-sizing: border-box; margin: 0; }
.topnav { position: absolute; top: 0; left: 0; right: 0; }
/* 顶部导航：MailHub 标志回主页，右侧三个入口，当前页高亮 */
.topnav { display: flex; align-items: center; gap: 20px; max-width: 860px; padding: 14px 24px; }
.topnav .brand { display: flex; align-items: center; gap: 8px; font-weight: 600; font-size: 15px; color: #1f2329; text-decoration: none; }
.topnav nav { margin-left: auto; display: flex; gap: 6px; }
.topnav nav a { color: #646a73; text-decoration: none; font-size: 14px; padding: 5px 12px; border-radius: 6px; }
.topnav nav a:hover { color: #1f2329; background: #e9ebef; }
.topnav nav a.on { color: #1f2329; font-weight: 500; background: #e9ebef; }
.topnav .brand svg { border-radius: 6px; }
body { position: relative; font-family: system-ui, "Microsoft YaHei", sans-serif; background: #f4f5f7; color: #1f2329; min-height: 100vh; display: flex; align-items: center; justify-content: center; }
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
<div class="topnav"><a class="brand" href="/"><svg width="22" height="22" viewBox="0 0 24 24" fill="none"><rect width="24" height="24" rx="6" fill='#2563eb'/><path d="M5 8.5c0-.8.7-1.5 1.5-1.5h11c.8 0 1.5.7 1.5 1.5v7c0 .8-.7 1.5-1.5 1.5h-11C5.7 17 5 16.3 5 15.5v-7z" fill='#fff'/><path d="M5.5 8.5l6.5 5 6.5-5" stroke='#2563eb' stroke-width="1.4" fill="none"/></svg>MailHub</a><nav><a href="/downloads/">下载</a><a href="/docs">文档</a><a href="/admin" class="on">管理</a></nav></div>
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

const ADMIN_CONSOLE_HTML: &str = r#"<!DOCTYPE html>
<html lang="zh-CN" xmlns="http://www.w3.org/1999/xhtml">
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
header .al { color: #646a73; text-decoration: none; font-size: 13px; padding: 5px 10px; border-radius: 6px; }
header .al:hover { color: #1f2329; background: #e9ebef; }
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
<a class="al" href="/">主页</a><a class="al" href="/downloads/">下载</a><a class="al" href="/docs">文档</a>
<button id="out">退出登录</button>
</header>
<main>
<section class="cards" id="stats"></section>
<section>
<h2>注册用户</h2>
<table>
<thead><tr><th>用户名</th><th>备注</th><th>状态</th><th>创建时间</th><th>上次上传</th><th>上传次数</th><th>云端版本</th><th>占用</th><th>操作</th></tr></thead>
<tbody id="acc"></tbody>
</table>
<p class="empty" id="accEmpty" hidden>还没有注册用户。</p>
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
      cell(a.username || a.id, "id"),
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
    ops.append(rowBtn("清空云端", "warn", () => resetAccount(a.id)));
    ops.append(rowBtn(a.status === "active" ? "停用" : "启用", "", async () => {
      await api("/admin/api/accounts/" + a.id + "/status", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ status: a.status === "active" ? "disabled" : "active" }),
      });
      loadAccounts(); loadStats();
    }));
    ops.append(rowBtn("删除", "danger", async () => {
      if (!confirm("删除用户 " + (a.username || a.id) + "：全部密文立即清除且无法恢复，用户名也会释放。确定吗？")) return;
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
  if (!confirm("清空该用户的云端全部版本并吊销其登录会话？\n旧密文没有用户密码无法解密（留着也是死数据）；设备下次同步会重新上传。确定吗？")) return;
  await api("/admin/api/accounts/" + id + "/reset", { method: "POST" });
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

// ---------- 公开文档页 ----------

/// MCP 使用文档，给 AI 助手直接抓取用的：不需要登录，纯静态、不引外部资源。
/// 内容和仓库 docs/MCP.md 保持一致，两边改要同步。
const DOCS_HTML: &str = r#"<!DOCTYPE html>
<html lang="zh-CN" xmlns="http://www.w3.org/1999/xhtml">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>MailHub MCP 使用说明</title>
<style>
:root { color-scheme: light; }
* { box-sizing: border-box; margin: 0; }
body { font-family: system-ui, "Microsoft YaHei", sans-serif; background: #f4f5f7; color: #1f2329; line-height: 1.7; }

/* 顶部导航：MailHub 标志回主页，右侧三个入口，当前页高亮 */
.topnav { display: flex; align-items: center; gap: 20px; max-width: 860px; margin: 0 auto; padding: 14px 24px 0; }
.topnav .brand { display: flex; align-items: center; gap: 8px; font-weight: 600; font-size: 15px; color: #1f2329; text-decoration: none; }
.topnav nav { margin-left: auto; display: flex; gap: 6px; }
.topnav nav a { color: #646a73; text-decoration: none; font-size: 14px; padding: 5px 12px; border-radius: 6px; }
.topnav nav a:hover { color: #1f2329; background: #e9ebef; }
.topnav nav a.on { color: #1f2329; font-weight: 500; background: #e9ebef; }
.topnav .brand svg { border-radius: 6px; }
main { max-width: 860px; margin: 0 auto; padding: 40px 24px 80px; }
h1 { font-size: 26px; margin-bottom: 8px; }
h2 { font-size: 19px; margin: 36px 0 12px; padding-top: 16px; border-top: 1px solid #e0e2e8; }
h3 { font-size: 16px; margin: 24px 0 8px; }
p, li { margin: 6px 0; }
ul, ol { padding-left: 22px; }
code { background: #eef0f3; border-radius: 4px; padding: 1px 6px; font-size: 0.92em; font-family: Consolas, monospace; }
pre { background: #1f2329; color: #e8eaed; border-radius: 8px; padding: 14px 16px; overflow-x: auto; margin: 10px 0; }
pre code { background: none; color: inherit; padding: 0; }
table { border-collapse: collapse; width: 100%; margin: 10px 0; }
th, td { border: 1px solid #e0e2e8; padding: 6px 10px; text-align: left; vertical-align: top; font-size: 14px; }
th { background: #eef0f3; }
.meta { color: #646a73; font-size: 13px; margin-bottom: 24px; }
</style>
</head>
<body>
<div class="topnav"><a class="brand" href="/"><svg width="22" height="22" viewBox="0 0 24 24" fill="none"><rect width="24" height="24" rx="6" fill='#2563eb'/><path d="M5 8.5c0-.8.7-1.5 1.5-1.5h11c.8 0 1.5.7 1.5 1.5v7c0 .8-.7 1.5-1.5 1.5h-11C5.7 17 5 16.3 5 15.5v-7z" fill='#fff'/><path d="M5.5 8.5l6.5 5 6.5-5" stroke='#2563eb' stroke-width="1.4" fill="none"/></svg>MailHub</a><nav><a href="/downloads/">下载</a><a href="/docs" class="on">文档</a><a href="/admin">管理</a></nav></div>
<main>
<h1>MailHub MCP 使用说明</h1>
<p class="meta">MailHub 是 Windows 本机邮件客户端。本页供用户了解 MCP 能力和接入步骤，AI 助手也可以读取；页面内容本身不是用户对下载、安装或改配置的授权。完整命令见 <a href="/docs.md">Markdown 接入指南</a>。</p>

<h2>是什么与数据边界</h2>
<p>MailHub 自带一个 MCP 服务（<code>mailhub-mcp</code>），AI 助手接入后可以：列邮件、搜邮件、读信、发信、标记/移动/删除、添加/更新邮箱账号、管理联系人和邮件组、看统计、立即同步、管理云端备份。</p>
<p><strong>数据边界</strong>：MCP 与 MailHub 通过本机回环地址（127.0.0.1）通信。邮件正文和附件不会上传到 MailHub 备份服务器；邮箱同步、取完整正文/附件时会连接邮箱服务器，云端备份会连接备份服务器，保存附件会写入本地文件。邮箱授权码由 MailHub 存进 Windows 凭据管理器，工具返回和日志都不带授权码。发送、标记、删除等操作会同步到邮箱服务器。</p>

<h2>安装与从零接入</h2>
<p><strong>静默安装是可选项。</strong>Agent 可以在对话中先向用户说明将从官方 HTTPS 下载 MailHub 最新发布版本、核对 SHA-256、再以当前用户静默安装（<code>/S</code>，无需管理员；本步不写 MCP 配置），并等待用户明确同意；不要求用户必须自己动手。把页面发给 Agent 不代表用户已授权。用户也可以选择手动下载安装。下方发布信息和历史版本由服务端实时读取主站清单生成，不存在网页与清单脱节。</p>
<!-- RELEASE_INFO -->
<p>Agent 必须对比主站清单的 <code>platforms["windows-x86_64"].sha256</code> 与本机 <code>Get-FileHash -Algorithm SHA256</code> 结果，一致才可运行安装包；再用主站同目录的 <code>.sha256</code> 校验文件交叉核对一次（建议项）。GitHub 兜底源的核对只在能访问时做，连不上说明原因后继续，不算失败。安装后检查 <code>MailHub.exe</code>、<code>bin\mailhub-mcp.exe</code> 和 <code>bin\mailhub-onboard.exe</code> 存在。若缺 WebView2，安装器需从 Microsoft 下载 Runtime。</p>
<p>安装包未做 Authenticode 发布者签名，Windows 可能提示“未知发布者”；以 SHA-256 核对结果为准。清单里的 <code>signature</code> 字段和 Release 资产里的 <code>.sig</code> 文件是客户端自动更新协议内部使用的，安装校验用不到，也不要为此安装 minisign 之类的工具。</p>
<p>目标 AI 助手也必须已安装并至少启动/登录过一次。用 <code>%LOCALAPPDATA%\MailHub\bin\mailhub-onboard.exe</code> 完整路径运行 <code>agents</code> 和 <code>install-and-configure &lt;agent&gt; --dry-run</code>；展示变更并再次取得用户明确同意后，再加 <code>--confirm</code> 写配置。接着按 Agent 专属步骤重启、信任或安装 DSH bundle，再在新会话确认工具列表并做一次只读调用。完整 PowerShell 步骤见 <a href="/docs.md">Markdown 从零接入指南</a>。</p>
<p>若不使用接入程序，可在 MailHub 的“设置 → MCP 接入”复制配置；各 Agent 配置格式不同，完整示例见 <a href="/docs.md">Markdown 指南</a>。首次 MCP 调用会尝试在后台拉起 MailHub 并等就绪再返回（慢机器冷启动最多等约 60 秒，没等到会提示重试），且本机端口 <code>41965</code> 必须可用。</p>

<h2>工具总览（13 个）</h2>
<table>
<tr><th>工具</th><th>用途</th></tr>
<tr><td><code>mail_accounts</code></td><td>列出邮箱账号、连接状态、是否已存授权码、未读数、文件夹（拿 account_id / folder_id）</td></tr>
<tr><td><code>mail_account_add</code></td><td>添加/更新邮箱账号（邮箱 + 授权码），保存后测收发连接</td></tr>
<tr><td><code>mail_list</code></td><td>按文件夹列邮件，最新在前</td></tr>
<tr><td><code>mail_search</code></td><td>全文搜索，支持 from: to: after: 等写法</td></tr>
<tr><td><code>mail_read</code></td><td>读一封邮件的正文和附件列表（不会标成已读）</td></tr>
<tr><td><code>mail_manage</code></td><td>标已读/未读、星标、移动、删除、下载完整正文</td></tr>
<tr><td><code>mail_send</code></td><td>发邮件，支持 to/cc/bcc、附件、回复串会话</td></tr>
<tr><td><code>mail_contacts</code></td><td>联系人增删改查、批量打标签、导入导出</td></tr>
<tr><td><code>mail_groups</code></td><td>邮件组（群发收件人集合）的新建/更新/删除/列出</td></tr>
<tr><td><code>mail_stats</code></td><td>收发统计、活跃时段、来往最多的人</td></tr>
<tr><td><code>mail_sync</code></td><td>立即同步、查看同步状态</td></tr>
<tr><td><code>mail_save_attachment</code></td><td>把附件存成本地文件</td></tr>
<tr><td><code>mail_backup</code></td><td>云端备份账号：注册/登录/上传/恢复</td></tr>
</table>
<p>不指定 <code>account_id</code> 时都用默认账号。</p>

<h2>常用工作流</h2>
<h3>找邮件并读</h3>
<pre><code>mail_sync {}
mail_search { "query": "from:张三 发票 after:7d" }
mail_read   { "id": 123 }</code></pre>
<h3>回复（自动带 In-Reply-To/References，客户端能串成会话）</h3>
<pre><code>mail_send { "reply_to": 123, "text": "收到了，明天给你。" }</code></pre>
<h3>发新邮件</h3>
<pre><code>mail_send { "to": ["李四 &lt;lisi@x.com&gt;"], "cc": ["wang@x.com"],
            "subject": "合同", "text": "见附件。",
            "attachments": ["D:/docs/合同.pdf"] }</code></pre>
<h3>群发</h3>
<p>先用 <code>mail_groups</code> 建组，再按组发（群发时把收件人放进密送可以互不见地址）：</p>
<pre><code>mail_groups { "action": "save", "name": "客户",
              "members": [{ "email": "a@x.com", "name": "阿一" }] }
mail_groups { "action": "list" }
mail_send   { "bcc": ["a@x.com", "b@x.com"], "subject": "通知", "text": "..." }</code></pre>
<h3>联系人分类</h3>
<p>标签建议用预置：同事/客户/供应商/家人/朋友/订阅。</p>
<pre><code>mail_contacts { "action": "tag",
                "contacts": [{ "email": "a@x.com", "tag": "客户" }] }</code></pre>

<h2>工具参数速查</h2>
<h3>mail_accounts</h3>
<p>无参数。返回每个账号的 <code>id</code>、邮箱、连接状态、<code>has_credentials</code>（是否已保存授权码）、未读数和文件夹列表（文件夹含 <code>id</code> 和显示名）。其它工具要用的 <code>account_id</code>、<code>folder_id</code> 都从这里拿。<code>has_credentials</code> 为 false 多半是云端恢复过但本机还没填授权码，用 <code>mail_account_add</code> 补上即可。</p>

<h3>mail_account_add</h3>
<p>添加或更新邮箱账号。授权码由 MailHub 存进 Windows 凭据管理器；返回不含授权码。</p>
<table>
<tr><th>参数</th><th>说明</th></tr>
<tr><td><code>email</code></td><td>邮箱地址（必填）</td></tr>
<tr><td><code>auth_code</code></td><td>邮箱授权码（必填；服务商设置里生成的客户端授权码，不是网页登录密码）</td></tr>
<tr><td><code>smtp_auth_code</code></td><td>SMTP 授权码，仅收发授权码不同时填</td></tr>
<tr><td><code>display_name</code> / <code>label</code></td><td>发件显示名 / 侧栏短名字，不填自动取邮箱前缀</td></tr>
<tr><td><code>provider</code></td><td>服务商 id（163、qq、sina、139、custom 等）；不填按邮箱自动识别</td></tr>
<tr><td><code>imap_host</code> / <code>imap_port</code></td><td>自定义 IMAP 服务器，端口默认 993（143 按 STARTTLS）</td></tr>
<tr><td><code>smtp_host</code> / <code>smtp_port</code></td><td>自定义 SMTP 服务器，端口默认 465（587 按 STARTTLS）</td></tr>
<tr><td><code>tls_mode</code></td><td>strict（默认）/ compat（放宽主机名校验，网易节点池）/ insecure（仅自签服务器）</td></tr>
<tr><td><code>test</code></td><td>保存后是否测试收发连接，默认 true；测试不发送邮件</td></tr>
<tr><td><code>update</code></td><td>邮箱已存在时是否更新授权码；必须先征得用户同意才能传 true</td></tr>
</table>
<p>邮箱已存在时不做任何改动，返回 <code>status: "exists"</code> 和现有账号信息，助手应先问用户是否更新授权码。保存成功但连接测试没全过时，账号会保留，返回里带 <code>test.imap_error</code> / <code>test.smtp_error</code> 和 <code>hint</code>。</p>

<h3>mail_list</h3>
<table>
<tr><th>参数</th><th>说明</th></tr>
<tr><td><code>role</code></td><td>inbox 收件箱（默认）/ sent / drafts / trash / junk / archive / all</td></tr>
<tr><td><code>account_id</code></td><td>只看这个账号</td></tr>
<tr><td><code>folder_id</code></td><td>指定文件夹（和 role 二选一）</td></tr>
<tr><td><code>unread_only</code> / <code>starred_only</code> / <code>attachments_only</code></td><td>过滤开关</td></tr>
<tr><td><code>limit</code> / <code>offset</code></td><td>翻页，默认 20，最多 100</td></tr>
</table>

<h3>mail_search</h3>
<p><code>query</code> 支持的写法：<code>from:</code> <code>to:</code> <code>subject:</code> <code>is:unread</code> <code>is:read</code> <code>is:starred</code> <code>has:attachment</code> <code>after:3d</code>（最近 3 天，也支持 <code>after:2026-01-01</code>）<code>before:</code> <code>account:</code> <code>folder:</code>；其余文字全文匹配，中文按字命中，不用分词。例：<code>from:张三 发票 after:7d</code>。</p>

<h3>mail_read</h3>
<table>
<tr><th>参数</th><th>说明</th></tr>
<tr><td><code>id</code></td><td>邮件 id（必填）</td></tr>
<tr><td><code>max_chars</code></td><td>正文最多返回多少字符，默认 20000</td></tr>
<tr><td><code>include_html</code></td><td>是否返回 HTML 原文，默认 false</td></tr>
</table>
<p>返回主题、发件人、时间、正文和 <code>attachments[]</code>（每个附件有 <code>id</code>、文件名、大小）。</p>

<h3>mail_manage</h3>
<table>
<tr><th>参数</th><th>说明</th></tr>
<tr><td><code>action</code></td><td><code>mark_read</code> <code>mark_unread</code> <code>star</code> <code>unstar</code> <code>delete</code>（移到已删除）<code>delete_forever</code>（彻底删，不可恢复）<code>move</code> <code>fetch_full</code>（下载完整正文和附件）</td></tr>
<tr><td><code>ids</code></td><td>邮件 id 列表；move 时必须属于同一个账号</td></tr>
<tr><td><code>to_folder_id</code> / <code>to</code></td><td>move 的目标，二选一（<code>to</code> 可以填角色名或文件夹显示名）</td></tr>
</table>

<h3>mail_send</h3>
<table>
<tr><th>参数</th><th>说明</th></tr>
<tr><td><code>to</code> / <code>cc</code> / <code>bcc</code></td><td>收件人列表，每项 <code>a@b.com</code> 或 <code>张三 &lt;a@b.com&gt;</code>；回复时可省略 to</td></tr>
<tr><td><code>subject</code></td><td>回复时不填 = 自动 "Re: 原主题"</td></tr>
<tr><td><code>text</code> / <code>html</code></td><td>只给 text 会自动生成对应 HTML；两个都给则互为备选</td></tr>
<tr><td><code>attachments</code></td><td>附件本地路径列表</td></tr>
<tr><td><code>account_id</code></td><td>用哪个账号发，不填 = 默认账号</td></tr>
<tr><td><code>reply_to</code></td><td>回复哪封（邮件 id）</td></tr>
</table>

<h3>mail_contacts</h3>
<p><code>action</code>：<code>list</code>（可按 <code>search</code> 关键字、<code>source</code> 过滤）| <code>get</code> | <code>add</code>（同邮箱已存在则更新）| <code>update</code> | <code>delete</code> | <code>tag</code>（<code>contacts</code> 传 <code>[{email, tag}]</code> 批量打标签，空串清除）| <code>promote</code>（自动收集转正式）| <code>enable</code> / <code>disable</code>（停用后写信联想不再带出）| <code>counts</code> | <code>import</code> / <code>export</code>（外部 JSON 通讯录文件）。</p>

<h3>mail_groups</h3>
<p><code>action</code>：<code>list</code>（含成员，群发前用它拿收件人名单）| <code>save</code>（传 <code>id</code> 更新、不传新建；组名全局唯一，成员 <code>[{email, name}]</code>，非法/重复邮箱自动丢弃）| <code>delete</code>。</p>
<p>邮件组随云端备份在多台电脑间同步：同名组合并成员（并集），删除不跨设备传播。</p>

<h3>mail_stats</h3>
<p><code>days</code>（默认 30）+ <code>account_id</code>。返回收发件数量、活跃时段、来往最多的人等。</p>

<h3>mail_sync</h3>
<p><code>account_id</code> 可选。触发一次立即同步并返回各账号同步状态。</p>

<h3>mail_save_attachment</h3>
<p><code>attachment_id</code>（来自 <code>mail_read</code> 的 <code>attachments[].id</code>）+ <code>path</code>（目录用原文件名，或完整文件路径；不填存到 MailHub 附件目录）。返回保存后的文件路径。</p>

<h3>mail_backup</h3>
<p><code>action</code>：<code>status</code>（登录和同步状态）| <code>register</code>（注册云端账号并开始备份）| <code>login</code>（换电脑后在本机登录已有账号）| <code>logout</code> | <code>upload</code>（立即上传）| <code>restore</code>（把服务器备份恢复到本机）| <code>change_password</code> | <code>unlink</code>（删除云端账号；<code>delete_cloud=true</code> 时必须同时传用户的云端 <code>password</code>，服务端校验通过才删）。</p>
<p>备份是零知识的：服务器只存密文，密码不出本机。恢复时本机已有的数据按邮箱对账号合并、通讯录取并集，不会覆盖丢失。</p>

<h2>按 Agent 接入</h2>
<p>干净电脑的逐步安装流程、PowerShell 命令、SHA-256 校验和完整配置格式以 <a href="/docs.md">在线 Markdown 指南（/docs.md）</a>为准。本页 HTML 是概览，避免在这里维护第二套易过期的安装命令。</p>
<p>AI 助手请注意：你的阅读工具可能把本页缓存成旧版。动手前先核对「最新版本」与 <a href="/downloads/latest.json">latest.json</a> 的 <code>version</code> 是否一致；对不上说明读到的是缓存，以 latest.json 的版本为准重新拉取文档。安装脚本实时拉取的清单永远是校验基准。</p>
<table>
<tr><th>Agent</th><th>接入后的激活步骤</th></tr>
<tr><td>ZCode</td><td>工具通常在当前会话出现；若没有再重载会话；工具名带 <code>mcp__mailhub__</code> 前缀</td></tr>
<tr><td>WorkBuddy</td><td>托盘完全退出再重启，面板里点“信任”，新建会话；工具名带 <code>mcp__mailhub__</code> 前缀</td></tr>
<tr><td>DeepSeekHarness</td><td>在 DSH 插件管理里安装 MailHub 生成的 <code>dsh-bundle</code> 文件夹，再重启并新建会话；工具名带 <code>mcp__mailhub__</code> 前缀</td></tr>
<tr><td>Codex</td><td>完全退出再重开并新建会话；可用 <code>codex mcp list</code> 检查注册</td></tr>
</table>
<p><code>verify --live</code> 只能证明配置和 MCP 协议探测通过，不代表 Agent 当前会话已经加载工具。完成上表的激活步骤后，检查工具列表并做一次只读调用：ZCode 通常当前会话即可见（没有再重载会话）；WorkBuddy、DSH、Codex 要按上表新建会话后再查。</p>

<h2>安全与隐私</h2>
<ul>
<li>MCP 与 MailHub 之间只在 <code>127.0.0.1</code> 通信，带启动时随机生成的令牌；令牌和授权码都不要写进日志或对话。</li>
<li>邮箱授权码只通过 <code>mail_account_add</code> 交给 MailHub 存进系统凭据库；工具返回和日志不带授权码，也不要把它写进记忆、会话摘要或日志。</li>
<li><code>mail_send</code> 会真实发出邮件，AI 助手发信前建议向用户确认收件人和内容。</li>
<li><code>mail_manage</code> 的 <code>delete_forever</code> 不可恢复，删除类操作同样建议先确认。</li>
</ul>
</main>
</body>
</html>
"#;

/// /docs.md：和 /docs 同内容的 Markdown 原文，编译期内嵌仓库 docs/MCP.md，给 AI 直读
const DOCS_MD: &str = include_str!("../../../docs/MCP.md");

/// GET /：产品主页，三个入口（下载/文档/管理），版本徽标和运行状态走 fetch。
const HOME_HTML: &str = r#"<!DOCTYPE html>
<html lang="zh-CN" xmlns="http://www.w3.org/1999/xhtml">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>MailHub — 本机邮件客户端</title>
<style>
:root { color-scheme: light; }
* { box-sizing: border-box; margin: 0; }
body { font-family: system-ui, "Microsoft YaHei", sans-serif; background: #f4f5f7; color: #1f2329; line-height: 1.7; min-height: 100vh; }

/* 顶部导航：MailHub 标志回主页，右侧三个入口，当前页高亮 */
.topnav { display: flex; align-items: center; gap: 20px; max-width: 860px; margin: 0 auto; padding: 14px 24px 0; }
.topnav .brand { display: flex; align-items: center; gap: 8px; font-weight: 600; font-size: 15px; color: #1f2329; text-decoration: none; }
.topnav nav { margin-left: auto; display: flex; gap: 6px; }
.topnav nav a { color: #646a73; text-decoration: none; font-size: 14px; padding: 5px 12px; border-radius: 6px; }
.topnav nav a:hover { color: #1f2329; background: #e9ebef; }
.topnav nav a.on { color: #1f2329; font-weight: 500; background: #e9ebef; }
.topnav .brand svg { border-radius: 6px; }
main { max-width: 860px; margin: 0 auto; padding: 40px 24px 60px; }
.hero { text-align: center; padding: 36px 0 44px; }
.hero .mark svg { border-radius: 14px; }
.hero h1 { font-size: 34px; margin: 14px 0 6px; }
.hero .tag { color: #646a73; max-width: 560px; margin: 0 auto; }
.hero .ver { margin-top: 14px; font-size: 14px; color: #646a73; }
.hero .ver b { color: #1f2329; }
.hero .ver a { color: #2563eb; text-decoration: none; font-weight: 500; }
.cards { display: grid; grid-template-columns: repeat(3, 1fr); gap: 16px; }
@media (max-width: 720px) { .cards { grid-template-columns: 1fr; } }
.card { background: #fff; border: 1px solid #e0e2e8; border-radius: 12px; padding: 22px; text-decoration: none; color: inherit; display: block; transition: box-shadow .15s, transform .15s; }
.card:hover { box-shadow: 0 4px 14px rgba(31, 35, 41, .08); transform: translateY(-2px); }
.card svg { color: #2563eb; }
.card h2 { font-size: 16px; margin: 10px 0 6px; }
.card p { font-size: 13.5px; color: #646a73; line-height: 1.65; }
.card .go { display: inline-block; margin-top: 12px; color: #2563eb; font-size: 13.5px; font-weight: 500; }
.foot { text-align: center; color: #8a9099; font-size: 13px; margin-top: 40px; }
.foot .dot { display: inline-block; width: 8px; height: 8px; border-radius: 50%; background: #22a06b; margin-right: 6px; }
.foot.down .dot { background: #d92d20; }
</style>
</head>
<body>
<div class="topnav"><a class="brand" href="/"><svg width="22" height="22" viewBox="0 0 24 24" fill="none"><rect width="24" height="24" rx="6" fill='#2563eb'/><path d="M5 8.5c0-.8.7-1.5 1.5-1.5h11c.8 0 1.5.7 1.5 1.5v7c0 .8-.7 1.5-1.5 1.5h-11C5.7 17 5 16.3 5 15.5v-7z" fill='#fff'/><path d="M5.5 8.5l6.5 5 6.5-5" stroke='#2563eb' stroke-width="1.4" fill="none"/></svg>MailHub</a><nav><a href="/downloads/">下载</a><a href="/docs">文档</a><a href="/admin">管理</a></nav></div>
<main>
<section class="hero">
  <div class="mark"><svg width="56" height="56" viewBox="0 0 24 24" fill="none"><rect width="24" height="24" rx="6" fill='#2563eb'/><path d="M5 8.5c0-.8.7-1.5 1.5-1.5h11c.8 0 1.5.7 1.5 1.5v7c0 .8-.7 1.5-1.5 1.5h-11C5.7 17 5 16.3 5 15.5v-7z" fill='#fff'/><path d="M5.5 8.5l6.5 5 6.5-5" stroke='#2563eb' stroke-width="1.4" fill="none"/></svg></div>
  <h1>MailHub</h1>
  <p class="tag">Windows 本机邮件客户端：多账号收发、全文检索、通讯录、统计，自带 MCP 服务让 AI 助手替你处理邮件。</p>
  <p class="ver" id="ver"><a href="/downloads/">获取最新版本</a></p>
</section>
<section class="cards">
  <a class="card" href="/downloads/">
    <svg width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3v12"/><path d="m8 11 4 4 4-4"/><path d="M4 21h16"/></svg>
    <h2>下载客户端</h2>
    <p>Windows 安装包，按当前用户安装，无需管理员权限。安装包带数字签名验证，升级走应用内自动更新。</p>
    <span class="go">前往下载 →</span>
  </a>
  <a class="card" href="/docs">
    <svg width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M4 19.5A2.5 2.5 0 0 1 6.5 17H20"/><path d="M6.5 2H20v20H6.5A2.5 2.5 0 0 1 4 19.5v-15A2.5 2.5 0 0 1 6.5 2z"/></svg>
    <h2>MCP 文档</h2>
    <p>把 MailHub 接入 AI 助手：收发、检索、群发、统计、添加邮箱账号的 13 个工具完整说明，可以直接把链接发给 AI 自己读。</p>
    <span class="go">查看文档 →</span>
  </a>
  <a class="card" href="/admin">
    <svg width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 3l8 3v6c0 4.5-3.4 7.9-8 9-4.6-1.1-8-4.5-8-9V6l8-3z"/></svg>
    <h2>管理后台</h2>
    <p>服务运行状态、注册用户、邀请码和用量管理。仅限管理员，登录后才显示数据。</p>
    <span class="go">进入后台 →</span>
  </a>
</section>
<p class="foot" id="foot"></p>
</main>
<script>
fetch('/downloads/latest.json', { cache: 'no-store' })
  .then((r) => { if (!r.ok) throw 0; return r.json(); })
  .then((m) => { document.getElementById('ver').innerHTML = '最新版本 <b>v' + m.version + '</b>　<a href="/downloads/">下载</a>'; })
  .catch(() => { document.getElementById('ver').innerHTML = '暂无发布版本，稍后再来看看'; });
fetch('/health').then((r) => r.json()).then((h) => {
  document.getElementById('foot').innerHTML = '<span class="dot"></span>服务运行中 · 服务端 v' + h.version;
}).catch(() => { const f = document.getElementById('foot'); f.textContent = '服务探测失败'; f.className = 'foot down'; });
</script>
</body>
</html>
"#;

// ---------- 路由 ----------

fn router(svc: Arc<Svc>) -> Router {
    Router::new()
        .route("/", get(home_page))
        .route("/health", get(health))
        .route("/docs", get(docs_page))
        .route("/docs.md", get(docs_markdown))
        .route("/v1/register", post(register))
        .route("/v1/login", post(login))
        .route("/v1/login/params", get(login_params))
        .route("/v1/logout", post(logout))
        .route("/v1/passwd", post(passwd))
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
            let users: i64 = db.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0)).unwrap_or(0);
            let versions: i64 = db.query_row("SELECT COUNT(*) FROM versions", [], |r| r.get(0)).unwrap_or(0);
            let bytes: i64 = db
                .query_row("SELECT COALESCE(SUM(size), 0) FROM versions", [], |r| r.get(0))
                .unwrap_or(0);
            let invites_left: i64 = db
                .query_row("SELECT COUNT(*) FROM invites WHERE used_at IS NULL", [], |r| r.get(0))
                .unwrap_or(0);
            println!("用户 {users} 个，快照 {versions} 份，占用 {bytes} 字节，未用邀请码 {invites_left} 个");
            0
        }
        ("list", _) => {
            let mut stmt = db
                .prepare("SELECT id, username, status, created_at, last_upload_at, uploads, remark FROM users ORDER BY created_at")
                .unwrap();
            let rows: Vec<(String, String, String, i64, Option<i64>, i64, String)> = stmt
                .query_map([], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?))
                })
                .unwrap()
                .filter_map(Result::ok)
                .collect();
            for (id, username, status, created, last, uploads, remark) in rows {
                println!("{username}({id})\t{status}\t创建于 {created}\t上次上传 {last:?}\t共 {uploads} 次\t备注 {remark}");
            }
            0
        }
        ("disable" | "enable", Some(id)) => {
            let target = if cmd == "disable" { "disabled" } else { "active" };
            let n = db
                .execute("UPDATE users SET status = ?2 WHERE id = ?1", rusqlite::params![id, target])
                .unwrap_or(0);
            println!("{id}: 更新 {n} 行，现在是 {target}");
            i32::from(n == 0)
        }
        ("delete", Some(id)) => {
            db.execute("DELETE FROM versions WHERE user_id = ?1", [id]).ok();
            let n = db.execute("DELETE FROM users WHERE id = ?1", [id]).unwrap_or(0);
            println!("{id}: 删除 {n} 个用户及其全部快照");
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

    #[test]
    fn http_date_matches_known_timestamps() {
        assert_eq!(http_date(0), "Thu, 01 Jan 1970 00:00:00 GMT");
        // 2026-12-27 05:16:00 UTC（date -u -d @1798348560）
        assert_eq!(http_date(1798348560), "Sun, 27 Dec 2026 05:16:00 GMT");
        // 闰年日：2024-02-29 12:00:00 UTC
        assert_eq!(http_date(1709208000), "Thu, 29 Feb 2024 12:00:00 GMT");
    }

    #[test]
    fn release_info_reads_downloads_dir_env() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("latest.json"),
            r#"{"version":"0.5.4","platforms":{"windows-x86_64":{"url":"https://mailhub-backup.meta-qa.cn/downloads/MailHub_0.5.4_x64-setup.exe","sha256":"5d317a81"}}}"#,
        )
        .unwrap();
        std::fs::write(
            tmp.path().join("versions.json"),
            r#"{"versions":[{"version":"0.5.4","pub_date":"2026-12-27T07:16:00Z","platforms":{"windows-x86_64":{"url":"https://mailhub-backup.meta-qa.cn/downloads/MailHub_0.5.4_x64-setup.exe","sha256":"5d317a81"}}}]}"#,
        )
        .unwrap();
        // SAFETY：测试进程里改环境变量；断言用的值与写入值一致，不依赖其他测试
        unsafe { std::env::set_var("MAILHUB_DOWNLOADS_DIR", tmp.path()) };
        let html = release_info_html();
        assert!(html.contains("v0.5.4"), "当前版本要在页面里：{html}");
        assert!(html.contains("5d317a81"), "SHA-256 要在页面里：{html}");
        assert!(html.contains(".sha256"), "校验文件链接要在页面里");
        assert!(html.contains("2026-12-27"), "发布日期要在历史版本表里");
        unsafe { std::env::remove_var("MAILHUB_DOWNLOADS_DIR") };
    }

    #[test]
    fn docs_page_fills_release_info_marker() {
        let body = DOCS_HTML.replace("<!-- RELEASE_INFO -->", "MARKER-FILLED");
        assert!(body.contains("MARKER-FILLED"));
        assert!(!body.contains("<!-- RELEASE_INFO -->"), "占位符必须只有一处");
    }

    #[test]
    fn docs_page_is_valid_xhtml_skeleton() {
        // /docs 按 application/xhtml+xml 下发，浏览器用 XML 解析器：doctype 必须大写，
        // 根元素必须带 xhtml 命名空间（否则浏览器不渲染成网页，整页显示 XML 节点树）
        assert!(DOCS_HTML.trim_start().starts_with("<!DOCTYPE html>"), "doctype 必须是 <!DOCTYPE html>");
        assert!(!DOCS_HTML.contains("<!doctype"), "不允许小写 doctype");
        const XHTML_ROOT: &str = "<html lang=\"zh-CN\" xmlns=\"http://www.w3.org/1999/xhtml\">";
        assert!(DOCS_HTML.contains(XHTML_ROOT), "docs 根元素应带 xhtml 命名空间");
        // 其余三个模板统一风格
        for (name, tpl) in [("admin_login", ADMIN_LOGIN_HTML), ("admin_console", ADMIN_CONSOLE_HTML), ("home", HOME_HTML)] {
            assert!(tpl.contains(XHTML_ROOT), "{name} 根元素应带 xhtml 命名空间");
        }
    }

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

    fn auth_token(token: &str) -> (header::HeaderName, axum::http::HeaderValue) {
        (header::AUTHORIZATION, format!("Bearer {token}").parse().unwrap())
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

    /// 测试里的 auth_key 派生：不用真 PBKDF2（省时间），只要注册和登录算的是同一个值
    fn derive_auth_key(password: &str, salt: &str) -> String {
        sha256_hex(&format!("{password}|{salt}"))
    }

    fn reg_body(username: &str, password: &str, extra: Value) -> Vec<u8> {
        let salt = sha256_hex(username); // 64 hex 字符，截断到 32 就是合法盐
        let mut body = json!({
            "username": username,
            "salt": &salt[..32],
            "kdf_iters": 50_000,
            "auth_key": derive_auth_key(password, &salt[..32]),
        });
        for (k, v) in extra.as_object().unwrap_or(&serde_json::Map::new()) {
            body[k] = v.clone();
        }
        body.to_string().into_bytes()
    }

    /// 注册并返回 (user_id, token, username, password)
    async fn register_account(app: &Router, username: &str, password: &str) -> (String, String, String, String) {
        let resp = call(app.clone(), "POST", "/v1/register", vec![], Some(reg_body(username, password, json!({})))).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body: Value =
            serde_json::from_slice(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).unwrap();
        (
            body["user_id"].as_str().unwrap().into(),
            body["token"].as_str().unwrap().into(),
            body["username"].as_str().unwrap().into(),
            password.into(),
        )
    }

    /// 按用户名+密码走真实登录流程（先取盐再派生），返回登录响应
    async fn login_call(app: &Router, username: &str, password: &str) -> Response {
        let resp = call(app.clone(), "GET", &format!("/v1/login/params?username={username}"), vec![], None).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let params: Value = serde_json::from_slice(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).unwrap();
        let salt = params["salt"].as_str().unwrap().to_string();
        let body = json!({ "username": username, "auth_key": derive_auth_key(password, &salt) }).to_string().into_bytes();
        call(app.clone(), "POST", "/v1/login", vec![], Some(body)).await
    }

    #[tokio::test]
    async fn full_backup_lifecycle() {
        let (svc, _tmp) = svc(false, &[]);
        let app = router(Arc::clone(&svc));
        let (id, token, _username, _password) = register_account(&app, "alice", "password123").await;
        assert_eq!(id.len(), 12);
        let auth = vec![auth_token(&token)];

        // 假令牌进不来
        let resp = call(app.clone(), "GET", "/v1/me", vec![auth_token("bogus-token-0123456789abcdef")], None).await;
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
        let resp = call(app.clone(), "GET", "/v1/me", vec![auth_token(&token)], None).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    /// 登录/登出/改密码的凭证生命周期
    #[tokio::test]
    async fn login_logout_passwd_flow() {
        let (svc, _tmp) = svc(false, &[]);
        let app = router(Arc::clone(&svc));
        let (id, token, _username, _password) = register_account(&app, "alice", "password123").await;

        // 密码错 → 401；对 → 换出第二个令牌，两个令牌同时有效
        let wrong = json!({"username": "alice", "auth_key": derive_auth_key("wrong-pass", &sha256_hex("alice")[..32])})
            .to_string()
            .into_bytes();
        let resp = call(app.clone(), "POST", "/v1/login", vec![], Some(wrong)).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        let resp = login_call(&app, "alice", "password123").await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body: Value = serde_json::from_slice(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).unwrap();
        let token2 = body["token"].as_str().unwrap().to_string();
        assert_ne!(token2, token);
        assert_eq!(call(app.clone(), "GET", "/v1/me", vec![auth_token(&token)], None).await.status(), StatusCode::OK);
        assert_eq!(call(app.clone(), "GET", "/v1/me", vec![auth_token(&token2)], None).await.status(), StatusCode::OK);

        // 改密码：换凭证后其它会话吊销，旧密码登录不了，新密码可以
        let new_salt = sha256_hex("alice-new");
        let passwd_body = json!({
            "salt": &new_salt[..32],
            "kdf_iters": 50_000,
            "auth_key": derive_auth_key("newpass456", &new_salt[..32]),
        })
        .to_string()
        .into_bytes();
        let resp = call(app.clone(), "POST", "/v1/passwd", vec![auth_token(&token)], Some(passwd_body)).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(call(app.clone(), "GET", "/v1/me", vec![auth_token(&token2)], None).await.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(call(app.clone(), "GET", "/v1/me", vec![auth_token(&token)], None).await.status(), StatusCode::OK);
        // params 返回的是新盐；旧密码按新盐派生出来对不上 verifier → 401
        let resp = login_call(&app, "alice", "password123").await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        let resp = login_call(&app, "alice", "newpass456").await;
        assert_eq!(resp.status(), StatusCode::OK);

        // 登出后令牌立刻失效
        let resp = call(app.clone(), "POST", "/v1/logout", vec![auth_token(&token)], None).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = call(app.clone(), "GET", "/v1/me", vec![auth_token(&token)], None).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        // 用户名被占用不能重复注册
        let resp = call(app.clone(), "POST", "/v1/register", vec![], Some(reg_body("alice", "whatever1", json!({})))).await;
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let _ = id;
    }

    #[tokio::test]
    async fn rejects_non_backup_and_oversize() {
        let (svc, _tmp) = svc(false, &[]);
        let app = router(Arc::clone(&svc));
        let (_id, token, _, _) = register_account(&app, "alice", "password123").await;
        let auth = vec![auth_token(&token)];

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
        let resp = call(app.clone(), "POST", "/v1/register", vec![], Some(reg_body("alice", "password123", json!({})))).await;
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let resp = call(
            app.clone(),
            "POST",
            "/v1/register",
            vec![],
            Some(reg_body("alice", "password123", json!({ "invite": "nope" }))),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let resp = call(
            app.clone(),
            "POST",
            "/v1/register",
            vec![],
            Some(reg_body("alice", "password123", json!({ "invite": "WELCOME" }))),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = call(
            app,
            "POST",
            "/v1/register",
            vec![],
            Some(reg_body("bob", "password123", json!({ "invite": "WELCOME" }))),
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
            Some(reg_body("bob", "password123", json!({ "invite": codes[0] }))),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body: Value = serde_json::from_slice(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).unwrap();
        let (id, token) = (body["user_id"].as_str().unwrap().to_string(), body["token"].as_str().unwrap().to_string());
        let client_auth = vec![auth_token(&token)];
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
        let (id, token, _username, _pw) = register_account(&app, "alice", "password123").await;
        let client_auth = vec![auth_token(&token)];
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

        // 清空云端：版本没了、会话吊销（设备必须重新同步）
        let resp = admin_post(&app, &auth, &format!("/admin/api/accounts/{id}/reset"), json!({})).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = call(app.clone(), "GET", "/v1/me", client_auth.clone(), None).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        // 重新登录后看到空云端
        let resp = login_call(&app, "alice", "password123").await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body: Value = serde_json::from_slice(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).unwrap();
        let fresh_token = body["token"].as_str().unwrap().to_string();
        let resp = call(app.clone(), "GET", "/v1/me", vec![auth_token(&fresh_token)], None).await;
        let body: Value = serde_json::from_slice(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).unwrap();
        assert_eq!(body["versions"], json!(0));
        assert_eq!(body["latest_version"], json!(0));

        // 运行时开关：打开后注册要邀请码，再关掉恢复宽松
        let resp = admin_post(&app, &auth, "/admin/api/config", json!({"invite_required": true})).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = call(app.clone(), "POST", "/v1/register", vec![], Some(reg_body("bob1", "password123", json!({})))).await;
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let resp = admin_post(&app, &auth, "/admin/api/invites", json!({"count": 1})).await;
        let body: Value = serde_json::from_slice(&axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap()).unwrap();
        let code = body["codes"][0].as_str().unwrap().to_string();
        let resp = call(
            app.clone(),
            "POST",
            "/v1/register",
            vec![],
            Some(reg_body("bob1", "password123", json!({ "invite": code }))),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = admin_post(&app, &auth, "/admin/api/config", json!({"invite_required": false})).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let resp = call(app.clone(), "POST", "/v1/register", vec![], Some(reg_body("bob2", "password123", json!({})))).await;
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
