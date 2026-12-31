//! 本地 HTTP 接口：只监听 127.0.0.1，请求要带 Bearer 令牌（令牌在数据目录的 runtime.json 里）。
//! MCP 进程和用户自己的脚本都通过它调用 MailHub，不直接碰 IMAP 连接。

mod handlers;

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde_json::json;

use crate::config::AppPaths;
use crate::error::{Error, ErrorKind, Result};
use crate::service::{RuntimeInfo, Service};

/// 接口出错时的统一返回：`{"error": {"kind", "message"}}`
pub struct ApiError(pub Error);

impl From<Error> for ApiError {
    fn from(e: Error) -> Self {
        Self(e)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match self.0.kind() {
            ErrorKind::NotFound => StatusCode::NOT_FOUND,
            ErrorKind::Offline => StatusCode::SERVICE_UNAVAILABLE,
            ErrorKind::Auth | ErrorKind::Config => StatusCode::UNPROCESSABLE_ENTITY,
            _ => StatusCode::BAD_REQUEST,
        };
        (status, Json(&self.0)).into_response()
    }
}

type Api<T> = std::result::Result<Json<T>, ApiError>;

fn ok<T: serde::Serialize>(v: T) -> Api<T> {
    Ok(Json(v))
}

/// 全部接口的路由表。桌面界面在进程内直接调它，本地 HTTP 服务把它挂到端口上
pub type ApiRouter = Router;

/// 全部接口的路由表。这里不带鉴权：对外开 HTTP 时再套一层令牌校验，
/// 桌面界面在进程内直接调（见 [`call_local`]），不经过网络。
pub fn router(service: Arc<Service>) -> ApiRouter {
    Router::new()
        .route("/api/health", get(handlers::health))
        .route("/api/accounts", get(handlers::list_accounts).post(handlers::save_account))
        .route("/api/accounts/default", post(handlers::set_default_account))
        .route("/api/accounts/test", post(handlers::test_account))
        .route("/api/accounts/{id}", delete(handlers::delete_account))
        .route("/api/presets", get(handlers::presets))
        .route("/api/folders", get(handlers::folders))
        .route("/api/messages", get(handlers::messages_get).post(handlers::messages_query))
        .route("/api/messages/{id}", get(handlers::message))
        .route("/api/messages/flags", post(handlers::flags))
        .route("/api/messages/delete", post(handlers::delete_messages))
        .route("/api/messages/move", post(handlers::move_messages))
        .route("/api/messages/fetch_full", post(handlers::fetch_full))
        .route("/api/messages/local-folders", post(handlers::messages_local_folders))
        .route("/api/local-folders", get(handlers::local_folders_list).post(handlers::local_folder_save))
        .route("/api/local-folders/{id}", delete(handlers::local_folder_delete))
        .route("/api/rules", get(handlers::rules_list).post(handlers::rule_save))
        .route("/api/rules/apply", post(handlers::rules_apply))
        .route("/api/rules/{id}", delete(handlers::rule_delete))
        .route("/api/send", post(handlers::send))
        .route("/api/drafts", get(handlers::drafts).post(handlers::save_draft))
        .route("/api/drafts/{id}", delete(handlers::delete_draft))
        .route("/api/attachments/{id}", get(handlers::download_attachment))
        .route("/api/attachments/{id}/save", post(handlers::save_attachment))
        .route("/api/contacts", get(handlers::contacts).post(handlers::save_contact))
        .route("/api/contacts/suggest", get(handlers::suggest))
        .route("/api/contacts/counts", get(handlers::contact_counts))
        .route("/api/contacts/import", post(handlers::contacts_import))
        .route("/api/contacts/export", post(handlers::contacts_export))
        .route("/api/contacts/promote", post(handlers::promote_contact))
        .route("/api/contacts/enabled", post(handlers::contact_set_enabled))
        .route("/api/contacts/{id}", delete(handlers::delete_contact))
        .route("/api/contacts/tag", post(handlers::contacts_tag))
        .route("/api/groups", get(handlers::groups_list).post(handlers::group_save))
        .route("/api/groups/{id}", delete(handlers::group_delete))
        .route("/api/stats", get(handlers::stats))
        .route(
            "/api/settings",
            get(handlers::get_settings)
                .post(handlers::save_settings)
                .patch(handlers::patch_settings),
        )
        .route("/api/storage", get(handlers::storage_info).post(handlers::set_storage_dir))
        .route("/api/backup/export", post(handlers::export_backup))
        .route("/api/backup/import", post(handlers::import_backup))
        .route("/api/online", get(handlers::online_status))
        .route("/api/online/register", post(handlers::online_register))
        .route("/api/online/login", post(handlers::online_login))
        .route("/api/online/logout", post(handlers::online_logout))
        .route("/api/online/upload", post(handlers::online_upload))
        .route("/api/online/restore", post(handlers::online_restore))
        .route("/api/online/password", post(handlers::online_change_password))
        .route("/api/online/unlink", post(handlers::online_unlink))
        .route("/api/sync", post(handlers::sync))
        .route("/api/status", get(handlers::status))
        .route("/api/mcp", get(handlers::mcp_setup))
        .fallback(handlers::not_found)
        .with_state(service)
}

/// 起服务：找可用端口、生成令牌、写 runtime.json。返回连接信息。
pub async fn start(service: Arc<Service>, paths: Arc<AppPaths>, preferred_port: u16) -> Result<RuntimeInfo> {
    let mut listener = None;
    let mut port = preferred_port;
    for candidate in preferred_port..preferred_port.saturating_add(20) {
        if let Ok(l) = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, candidate)).await {
            // 传 0 进来就是"随便挑一个"，以系统实际分配的为准
            port = l.local_addr().map(|a| a.port()).unwrap_or(candidate);
            listener = Some(l);
            break;
        }
    }
    let listener = listener.ok_or_else(|| Error::general("本地服务端口被占用，请检查 41965 附近的端口"))?;
    let info = RuntimeInfo {
        port,
        token: format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        ),
        pid: std::process::id(),
        version: env!("CARGO_PKG_VERSION").into(),
    };
    let app = router(service.clone()).layer(middleware::from_fn_with_state(service.clone(), auth));

    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, app).await {
            tracing::error!(target: "mailhub_core::http", error = %e, "本地服务异常退出");
        }
    });

    let text = serde_json::to_string_pretty(&info)?;
    std::fs::write(&paths.runtime, text)?;
    service.set_runtime(info.clone());
    tracing::info!(target: "mailhub_core::http", port, "本地服务已启动");
    Ok(info)
}

/// 进程内直接调接口（桌面界面用）：和 HTTP、MCP 走同一套处理器。
/// 返回状态码和 JSON 响应体；出错时响应体就是 `{"kind", "message"}`。
pub async fn call_local(router: &Router, method: &str, url: &str, body: Option<serde_json::Value>) -> (StatusCode, serde_json::Value) {
    use tower::ServiceExt;

    let builder = Request::builder().method(method).uri(url);
    let req = match body {
        Some(v) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(v.to_string())),
        None => builder.body(Body::empty()),
    };
    let resp = match req {
        Ok(r) => router.clone().oneshot(r).await.expect("路由不返回错误"),
        Err(e) => return (StatusCode::BAD_REQUEST, json!({ "kind": "general", "message": e.to_string() })),
    };
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024 * 1024)
        .await
        .unwrap_or_default();
    let value = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, value)
}

/// MCP 进程启动时读 runtime.json 找主程序
pub fn read_runtime(paths: &AppPaths) -> Result<RuntimeInfo> {
    let text = std::fs::read_to_string(&paths.runtime)
        .map_err(|_| Error::offline("MailHub 主程序没有在运行"))?;
    serde_json::from_str(&text).map_err(|_| Error::offline("MailHub 主程序没有在运行"))
}

/// 不逐字节短路比较，避免用响应时间猜令牌
fn token_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

async fn auth(State(service): State<Arc<Service>>, req: Request<Body>, next: Next) -> Response {
    let path = req.uri().path();
    if path == "/api/health" {
        return next.run(req).await;
    }
    let expected = service.runtime().map(|r| r.token).unwrap_or_default();
    let given = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .unwrap_or("");
    if expected.is_empty() || !token_eq(given, &expected) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": { "kind": "unauthorized", "message": "缺少或错误的令牌" } })),
        )
            .into_response();
    }
    next.run(req).await
}

// ---------- 小工具 ----------

/// 解析 URL 查询串（自己做，少一个依赖）
pub(crate) fn query(uri: &axum::http::Uri) -> HashMap<String, String> {
    let mut map = HashMap::new();
    if let Some(q) = uri.query() {
        for pair in q.split('&').filter(|p| !p.is_empty()) {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            map.insert(url_decode(k), url_decode(v));
        }
    }
    map
}

pub fn url_decode(s: &str) -> String {
    let bytes = s.replace('+', " ").into_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(v) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `filename*=UTF-8''...` 形式的文件名（RFC 5987）
pub(crate) fn encoded_filename(name: &str) -> String {
    let mut out = String::new();
    for b in name.bytes() {
        let keep = b.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&b);
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_query_values() {
        let uri: axum::http::Uri = "/api/messages?q=%E9%A1%B9%E7%9B%AE+%E5%91%A8%E6%8A%A5&x=a%2Bb".parse().unwrap();
        let q = query(&uri);
        assert_eq!(q.get("q").unwrap(), "项目 周报");
        assert_eq!(q.get("x").unwrap(), "a+b");
        assert_eq!(q.get("none"), None);
    }

    #[test]
    fn encodes_filenames() {
        assert_eq!(encoded_filename("a b.pdf"), "a%20b.pdf");
        assert_eq!(encoded_filename("报表.xlsx"), "%E6%8A%A5%E8%A1%A8.xlsx");
    }

    #[test]
    fn token_compare() {
        assert!(token_eq("abc", "abc"));
        assert!(!token_eq("abc", "abd"));
        assert!(!token_eq("abc", "ab"));
    }
}
