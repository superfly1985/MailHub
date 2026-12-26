//! MailHub 在线备份服务端。零知识设计：客户端加密后才上传，这里只存 `MAILHUBBK1`
//! 开头的密文，数据库里没有任何明文敏感信息，也没有邮箱、手机号这类个人资料。
//!
//! 部署形态：只听 `127.0.0.1`，TLS 终结和限流都由 nginx 负责，没有网页界面。
//! 管理操作用本二进制的子命令（SSH 上去敲：`mailhub-backupd admin-stats` 等）。
//!
//! 两个密钥各管各的：恢复密钥 = 账号凭证（服务器用它认人）；备份密码 = 加密密钥
//! （只存在客户端，服务器永远见不到）。


use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, RawQuery, State};
use axum::http::{header, HeaderName, StatusCode};
use axum::response::{IntoResponse, Response};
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
    invite_required: bool,
    started: Instant,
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
           uploads        INTEGER NOT NULL DEFAULT 0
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
         );",
    )?;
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
        "invite_required": s.invite_required,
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
        if s.invite_required {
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
                .prepare("SELECT id, status, created_at, last_upload_at, uploads FROM accounts ORDER BY created_at")
                .unwrap();
            let rows: Vec<(String, String, i64, Option<i64>, i64)> = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
                .unwrap()
                .filter_map(Result::ok)
                .collect();
            for (id, status, created, last, uploads) in rows {
                println!("{id}\t{status}\t创建于 {created}\t上次上传 {last:?}\t共 {uploads} 次");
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
        _ => {
            eprintln!("未知命令。可用：admin-stats | admin-list | admin-disable <id> | admin-enable <id> | admin-delete <id> | admin-invite [数量]");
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
        invite_required: std::env::var("MAILHUB_BACKUP_INVITE_REQUIRED").is_ok_and(|v| v == "1"),
        started: Instant::now(),
        db: Mutex::new(db),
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
        for code in invites {
            db.execute("INSERT INTO invites(code, created_at) VALUES (?1, 1)", [code]).unwrap();
        }
        (
            Arc::new(Svc { db: Mutex::new(db), max_versions: 3, invite_required, started: Instant::now() }),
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
