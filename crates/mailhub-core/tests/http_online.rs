//! 云端账号接口的集成测试：HTTP 层（含阻塞线程池）+ 假备份服务器，全链路走通。

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use mailhub_core::config::AppPaths;
use mailhub_core::error::Result;
use mailhub_core::http;
use mailhub_core::secret::SecretStore;
use mailhub_core::service::Service;
use serde_json::{json, Value};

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

/// 最小假服务器：只回 health/register/login/me/backup，鉴权就是令牌比对
fn fake_server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = Arc::clone(&stop);
    std::thread::spawn(move || {
        let mut creds: Option<(String, String, u32, String)> = None; // username, salt, iters, auth_key
        let mut token = String::new();
        let mut versions: Vec<Vec<u8>> = Vec::new();
        while let Ok((stream, _)) = listener.accept() {
            if stop2.load(Ordering::Relaxed) {
                break;
            }
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                break;
            }
            let mut parts = line.trim().split_whitespace();
            let method = parts.next().unwrap_or("").to_string();
            let full_path = parts.next().unwrap_or("").to_string();
            // 客户端上传会带 ?base=N，路由匹配只看路径
            let path = full_path.split('?').next().unwrap_or("").to_string();
            let mut len = 0usize;
            let mut auth = String::new();
            loop {
                let mut h = String::new();
                if reader.read_line(&mut h).unwrap_or(0) == 0 {
                    break;
                }
                let t = h.trim_end();
                if t.is_empty() {
                    break;
                }
                let lower = t.to_ascii_lowercase();
                if lower.starts_with("content-length:") {
                    len = lower[15..].trim().parse().unwrap_or(0);
                }
                if lower.starts_with("authorization:") {
                    auth = t[14..].trim().to_string();
                }
            }
            let mut body = vec![0u8; len];
            if len > 0 && reader.read_exact(&mut body).is_err() {
                break;
            }
            let logged_in = !token.is_empty() && auth == format!("Bearer {token}");
            let (code, out): (u16, Vec<u8>) = match (method.as_str(), path.as_str()) {
                ("GET", "/health") => (200, json!({"ok": true, "invite_required": false}).to_string().into_bytes()),
                ("POST", "/v1/register") => {
                    let p: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                    let username = p["username"].as_str().unwrap_or("").to_string();
                    if username.is_empty() {
                        (422, json!({"kind": "config", "message": "这个用户名已经被注册了"}).to_string().into_bytes())
                    } else {
                        creds = Some((username.clone(), p["salt"].as_str().unwrap_or("").into(), p["kdf_iters"].as_u64().unwrap_or(0) as u32, p["auth_key"].as_str().unwrap_or("").into()));
                        token = "tk-registered".into();
                        (200, json!({"token": token, "user_id": "user1", "username": username, "max_versions": 5}).to_string().into_bytes())
                    }
                }
                ("GET", "/v1/login/params") => {
                    let name = full_path.split('?').nth(1).unwrap_or("");
                    let name = name.split('&').find_map(|p| p.strip_prefix("username=")).unwrap_or("");
                    match creds.as_ref().filter(|(u, _, _, _)| u == name) {
                        Some((_, salt, iters, _)) => (200, json!({"salt": salt, "kdf_iters": iters}).to_string().into_bytes()),
                        None => (404, json!({"kind": "not_found", "message": "参数缺失"}).to_string().into_bytes()),
                    }
                }
                ("POST", "/v1/login") => {
                    let p: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                    let username = p["username"].as_str().unwrap_or("");
                    let auth_key = p["auth_key"].as_str().unwrap_or("");
                    match creds.as_ref().filter(|(u, _, _, k)| u == username && k == auth_key) {
                        Some((u, _, _, _)) => {
                            token = "tk-login".into();
                            (200, json!({"token": token, "user_id": "user1", "username": u, "max_versions": 5}).to_string().into_bytes())
                        }
                        None => (401, json!({"kind": "auth", "message": "用户名或密码不对"}).to_string().into_bytes()),
                    }
                }
                ("POST", "/v1/logout") if logged_in => {
                    token.clear();
                    (200, json!({"ok": true}).to_string().into_bytes())
                }
                ("PUT", "/v1/backup") if logged_in && body.starts_with(b"MAILHUBBK1") => {
                    versions.push(body.clone());
                    (200, json!({"version": versions.len(), "size": body.len(), "max_versions": 5}).to_string().into_bytes())
                }
                ("GET", "/v1/me") if logged_in => {
                    (200, json!({"account_id": "user1", "versions": versions.len(), "latest_version": versions.len(), "used_bytes": 1}).to_string().into_bytes())
                }
                ("GET", "/v1/backup") if logged_in => (200, versions.last().cloned().unwrap_or_default()),
                _ => (401, json!({"kind": "auth", "message": "鉴权失败"}).to_string().into_bytes()),
            };
            let head = format!("HTTP/1.1 {code} T\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n", out.len());
            let mut sock = reader.into_inner();
            let _ = sock.write_all(head.as_bytes());
            let _ = sock.write_all(&out);
        }
    });
    base
}

async fn call(router: &http::ApiRouter, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
    let (status, value) = http::call_local(router, method, path, body).await;
    (status.as_u16(), value)
}

#[tokio::test]
async fn online_backup_http_endpoints() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = Arc::new(AppPaths::with_root(tmp.path().join("data")).unwrap());
    let service = Arc::new(Service::open_with_secrets(paths, Arc::new(MemStore::default())).unwrap());
    let router = http::router(Arc::clone(&service));
    let base = fake_server();
    // 服务地址写进绑定状态（生产上是注册时定下来的）
    service
        .ctx()
        .store
        .set_kv("online", &json!({"server": base}).to_string())
        .unwrap();

    // 未登录时的状态 + 探测
    let (status, v) = call(&router, "GET", "/api/online?ping=1", None).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["enabled"], json!(false));
    assert_eq!(v["logged_in"], json!(false));
    assert_eq!(v["reachable"], json!(true));
    assert_eq!(v["invite_required"], json!(false));

    // 注册：HTTP 层走阻塞线程池，用户名/密码缺一不可
    let (status, err) = call(&router, "POST", "/api/online/register", Some(json!({"password": "password123"}))).await;
    assert_eq!(status, 422, "{err}");
    let (status, v) = call(&router, "POST", "/api/online/register", Some(json!({"username": "alice", "password": "password123"}))).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["upload"]["version"], json!(1));
    assert_eq!(v["username"], json!("alice"));

    // 状态：已登录 + 最近上传
    let (status, v) = call(&router, "GET", "/api/online", None).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["enabled"], json!(true));
    assert_eq!(v["logged_in"], json!(true));
    assert_eq!(v["username"], json!("alice"));
    assert_eq!(v["last_version"], json!(1));

    // 手动上传 + 恢复
    let (status, v) = call(&router, "POST", "/api/online/upload", None).await;
    assert_eq!(status, 200, "{v}");
    let (status, v) = call(&router, "POST", "/api/online/restore", Some(json!({}))).await;
    assert_eq!(status, 200, "{v}");

    // 登出后上传被拦（未登录）
    let (status, v) = call(&router, "POST", "/api/online/logout", None).await;
    assert_eq!(status, 200, "{v}");
    let (status, err) = call(&router, "POST", "/api/online/upload", None).await;
    assert_eq!(status, 422, "{err}");

    // 重新登录，接着能传
    let (status, v) = call(&router, "POST", "/api/online/login", Some(json!({"username": "alice", "password": "password123"}))).await;
    assert_eq!(status, 200, "{v}");
    let (status, _) = call(&router, "POST", "/api/online/upload", None).await;
    assert_eq!(status, 200);
}
