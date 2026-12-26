//! 存储位置和备份接口的集成测试：走同一条路由表，不碰真实凭据库和数据目录。

use std::collections::HashMap;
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

async fn call(router: &http::ApiRouter, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
    let (status, value) = http::call_local(router, method, path, body).await;
    (status.as_u16(), value)
}

#[tokio::test]
async fn storage_and_backup_endpoints() {
    let tmp = tempfile::tempdir().unwrap();
    let paths = Arc::new(AppPaths::with_root(tmp.path().join("data")).unwrap());
    let service = Arc::new(Service::open_with_secrets(paths, Arc::new(MemStore::default())).unwrap());
    let router = http::router(Arc::clone(&service));

    // 存储信息：指向临时数据目录
    let (status, info) = call(&router, "GET", "/api/storage", None).await;
    assert_eq!(status, 200, "{info}");
    assert_eq!(info["changeable"], json!(true));
    assert!(info["data_dir"].as_str().unwrap().contains("data"));
    assert!(info["size_bytes"].as_u64().unwrap() > 0);

    // 相对路径改位置会被校验拦下（不会写任何指针文件）
    let (status, err) = call(&router, "POST", "/api/storage", Some(json!({ "path": "relative/dir" }))).await;
    assert_eq!(status, 422, "{err}");
    assert_eq!(err["kind"], "config");

    // 一个账号 + 一位联系人
    let (status, v) = call(
        &router,
        "POST",
        "/api/accounts",
        Some(json!({ "email": "b@163.com", "auth_code": "code-1", "display_name": "乙" })),
    )
    .await;
    assert_eq!(status, 200, "{v}");
    let (status, v) = call(&router, "POST", "/api/contacts", Some(json!({ "email": "x@qq.com", "name": "小徐" }))).await;
    assert_eq!(status, 200, "{v}");

    // 导出：账号和联系人都在里面，文件以 MAILHUBBK1 开头
    let file = tmp.path().join("out").join("bak.mailhubbak");
    let (status, v) = call(
        &router,
        "POST",
        "/api/backup/export",
        Some(json!({ "password": "pw1234", "path": file.to_string_lossy() })),
    )
    .await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["accounts"], json!(1));
    assert_eq!(v["contacts"], json!(1));
    let blob = std::fs::read(&file).unwrap();
    assert_eq!(&blob[..10], b"MAILHUBBK1");

    // 缺密码、密码不对都进不来
    let (status, err) = call(&router, "POST", "/api/backup/import", Some(json!({ "path": file.to_string_lossy() }))).await;
    assert_eq!(status, 422, "{err}");
    let (status, err) = call(
        &router,
        "POST",
        "/api/backup/import",
        Some(json!({ "path": file.to_string_lossy(), "password": "wrong" })),
    )
    .await;
    assert_eq!(status, 422, "{err}");
    assert!(err["message"].as_str().unwrap().contains("密码"));

    // 正确密码恢复：账号和联系人对上现有记录，不重复
    let (status, v) = call(
        &router,
        "POST",
        "/api/backup/import",
        Some(json!({ "path": file.to_string_lossy(), "password": "pw1234" })),
    )
    .await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v["accounts"], json!(1));
    assert_eq!(v["contacts_kept"], json!(1));
    assert_eq!(v["contacts_new"], json!(0));
    // 授权码还在（从备份里归位）：账号列表里的 has_password 就是凭据库里有货
    let (status, v) = call(&router, "GET", "/api/accounts", None).await;
    assert_eq!(status, 200, "{v}");
    assert_eq!(v[0]["has_password"], json!(true));
    assert_eq!(v[0]["email"], json!("b@163.com"));
}
