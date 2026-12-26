//! 本地 HTTP 接口：令牌校验，以及桌面界面用的进程内直调。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use mailhub_core::config::AppPaths;
use mailhub_core::error::Result;
use mailhub_core::http;
use mailhub_core::secret::SecretStore;
use mailhub_core::service::Service;
use serde_json::{json, Value};

// ---------- 内存凭据库 ----------

#[derive(Default)]
struct MemStore(Mutex<HashMap<String, String>>);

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

fn new_service() -> (tempfile::TempDir, Arc<Service>) {
    let dir = tempfile::tempdir().unwrap();
    let paths = Arc::new(AppPaths::with_root(dir.path().join("data")).unwrap());
    let service = Service::open_with_secrets(paths, Arc::new(MemStore::default())).unwrap();
    (dir, Arc::new(service))
}

/// 裸发一个 GET，返回 (状态码, 响应正文)
async fn raw_get(port: u16, path: &str, token: Option<&str>) -> (u16, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let auth = token.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
    let req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n{auth}\r\n");
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    let text = String::from_utf8_lossy(&buf).into_owned();
    let status = text.split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap();
    (status, text)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_health_is_open_without_token() {
    let (_dir, service) = new_service();
    let info = http::start(service.clone(), service.ctx().paths.clone(), 0).await.unwrap();
    assert_ne!(info.port, 0);
    assert_eq!(info.token.len(), 64);

    let (status, _) = raw_get(info.port, "/api/health", None).await;
    assert_eq!(status, 200);

    let (status, body) = raw_get(info.port, "/api/accounts", None).await;
    assert_eq!(status, 401, "{body}");
    assert!(body.contains("缺少或错误的令牌"));

    let (status, _) = raw_get(info.port, "/api/accounts", Some("wrong-token")).await;
    assert_eq!(status, 401);

    let (status, body) = raw_get(info.port, "/api/accounts", Some(&info.token)).await;
    assert_eq!(status, 200, "{body}");
    assert!(body.ends_with("[]"), "还没有账号，应该是空数组: {body}");

    // MCP 进程靠 runtime.json 找过来
    let runtime = http::read_runtime(&service.ctx().paths).unwrap();
    assert_eq!((runtime.port, runtime.token), (info.port, info.token));
    assert_eq!(runtime.pid, std::process::id());
    service.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn in_process_calls_share_the_handlers() {
    let (_dir, service) = new_service();
    let router = http::router(service.clone());

    let (status, body) = http::call_local(&router, "GET", "/api/presets", None).await;
    assert_eq!(status, 200);
    let presets = body.as_array().expect("预设是数组");
    assert!(presets.iter().any(|p| p["id"] == "163"), "{body}");

    let (status, body) = http::call_local(&router, "GET", "/api/nope", None).await;
    assert_eq!(status, 404);
    assert_eq!(body["kind"], "not_found", "{body}");

    // 空账号提交不上去，错误体带着类别，界面按类别提示
    let (status, body) = http::call_local(&router, "POST", "/api/accounts", Some(json!({}))).await;
    assert_eq!(status, 422, "{body}");
    assert_eq!(body["kind"], "config");
    assert!(body["message"].as_str().is_some_and(|m| !m.is_empty()));

    let (status, body) = http::call_local(&router, "POST", "/api/messages/flags", Some(Value::Null)).await;
    assert_eq!(status, 422, "请求体不对: {body}");
    service.shutdown();
}
