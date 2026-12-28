//! 批量操作：去重、整体校验、跨账号拒绝、提示汇总和响应兼容。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use mailhub_core::address::Addr;
use mailhub_core::config::AppPaths;
use mailhub_core::db::{NewMessage, Store};
use mailhub_core::error::{ErrorKind, Result};
use mailhub_core::http;
use mailhub_core::model::*;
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

fn new_service() -> (tempfile::TempDir, Arc<Service>, Arc<Store>) {
    let dir = tempfile::tempdir().unwrap();
    let paths = Arc::new(AppPaths::with_root(dir.path().join("data")).unwrap());
    let service = Arc::new(Service::open_with_secrets(paths, Arc::new(MemStore::default())).unwrap());
    let store = service.ctx().store.clone();
    (dir, service, store)
}

fn add_account(store: &Store, id: &str, email: &str) {
    let server = ServerConf {
        host: "127.0.0.1".into(),
        port: 1,
        security: Security::None,
        username: String::new(),
    };
    let account = Account {
        id: id.into(),
        email: email.into(),
        display_name: id.into(),
        label: id.into(),
        provider: "custom".into(),
        imap: server.clone(),
        smtp: server,
        tls_mode: TlsMode::Strict,
        is_default: false,
        enabled: false,
        poll_interval_secs: 60,
        idle_enabled: false,
        initial_sync_days: 90,
        sort: 0,
        created_at: 0,
    };
    store.insert_account(&account).unwrap();
}

fn add_folder(store: &Store, account_id: &str, name: &str, role: FolderRole, sort: i32) -> i64 {
    store
        .upsert_folder(account_id, name, name, role, "/", sort)
        .unwrap()
}

fn add_message(
    store: &Store,
    account_id: &str,
    folder_id: i64,
    uid: Option<u32>,
    subject: &str,
    date: i64,
) -> i64 {
    let msg = NewMessage {
        account_id: account_id.to_string(),
        folder_id,
        uid,
        message_id: Some(format!("<{subject}@test.local>")),
        subject: subject.to_string(),
        from: Addr::new("发件人", "sender@test.local"),
        to: vec![Addr::new("我", "me@test.local")],
        date,
        unread: true,
        downloaded: true,
        ..Default::default()
    };
    store.upsert_message(&msg).unwrap().0
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn set_flags_dedups_keeps_order_and_collects_all_warnings() {
    let (_dir, service, store) = new_service();
    add_account(&store, "a1", "a1@test.local");
    let inbox = add_folder(&store, "a1", "INBOX", FolderRole::Inbox, 0);
    let archive = add_folder(&store, "a1", "Archive", FolderRole::Archive, 1);
    let m1 = add_message(&store, "a1", inbox, Some(1), "一", 100);
    let m2 = add_message(&store, "a1", inbox, Some(2), "二", 101);
    let m3 = add_message(&store, "a1", archive, Some(1), "三", 102);

    let r = service
        .set_flags(&[m2, m1, m2, m3, m1], Some(false), None)
        .await
        .unwrap();
    assert_eq!(r.affected, 3, "重复 ID 只算一次");
    assert_eq!(r.warnings.len(), 2, "两个文件夹的提示都要保留: {:?}", r.warnings);
    assert!(r.warnings.iter().all(|w| w.contains("未连接")), "{:?}", r.warnings);
    assert_eq!(r.warning(), Some(r.warnings.join("；")));
    for id in [m1, m2, m3] {
        assert!(!store.get_summary(id).unwrap().unread);
    }
    let pending = store.list_pending("a1").unwrap();
    let uids: Vec<u32> = pending.iter().map(|p| p.uid).collect();
    assert_eq!(
        uids,
        vec![2, 1, 1],
        "去重保持首次出现顺序，分组也按首次出现顺序: {pending:?}"
    );
    assert!(pending.iter().all(|p| p.op["type"] == "flags"));
    service.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_id_rejects_batch_before_any_mutation() {
    let (_dir, service, store) = new_service();
    add_account(&store, "a1", "a1@test.local");
    let inbox = add_folder(&store, "a1", "INBOX", FolderRole::Inbox, 0);
    let archive = add_folder(&store, "a1", "Archive", FolderRole::Archive, 1);
    let _trash = add_folder(&store, "a1", "Trash", FolderRole::Trash, 2);
    let m1 = add_message(&store, "a1", inbox, Some(1), "一", 100);
    let missing = 999_999;

    let err = service
        .set_flags(&[m1, missing], Some(false), Some(true))
        .await
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::NotFound);
    assert!(store.get_summary(m1).unwrap().unread, "无效 ID 时前面的邮件也不能改");
    assert!(store.list_pending("a1").unwrap().is_empty());

    let err = service.delete_messages(&[m1, missing], false).await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::NotFound);
    assert_eq!(
        store.get_summary(m1).unwrap().folder_id,
        inbox,
        "无效 ID 时前面的邮件不能被删/移走"
    );
    assert!(store.list_pending("a1").unwrap().is_empty());

    let err = service.move_messages(&[m1, missing], archive).await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::NotFound);
    let s = store.get_summary(m1).unwrap();
    assert_eq!(s.folder_id, inbox);
    assert_eq!(s.uid, Some(1), "不能提前摘掉 uid");
    assert!(store.list_pending("a1").unwrap().is_empty());

    let _ = service.move_messages(&[m1], missing).await.unwrap_err();
    assert_eq!(store.get_summary(m1).unwrap().folder_id, inbox);
    assert!(store.list_pending("a1").unwrap().is_empty());
    service.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cross_account_move_rejected_without_any_mutation() {
    let (_dir, service, store) = new_service();
    add_account(&store, "a1", "a1@test.local");
    add_account(&store, "a2", "a2@test.local");
    let a1_inbox = add_folder(&store, "a1", "INBOX", FolderRole::Inbox, 0);
    let a1_archive = add_folder(&store, "a1", "Archive", FolderRole::Archive, 1);
    let a2_inbox = add_folder(&store, "a2", "INBOX", FolderRole::Inbox, 0);
    let a2_archive = add_folder(&store, "a2", "Archive", FolderRole::Archive, 1);
    let m1 = add_message(&store, "a1", a1_inbox, Some(1), "一", 100);
    let m2 = add_message(&store, "a2", a2_inbox, Some(1), "二", 101);

    for target in [a1_archive, a2_archive] {
        let err = service.move_messages(&[m1, m2], target).await.unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Config);
        assert!(err.to_string().contains("不能把邮件移到别的账号下"));

        let s1 = store.get_summary(m1).unwrap();
        assert_eq!(s1.folder_id, a1_inbox, "同账号的那封也不能先被挪走");
        assert_eq!(s1.uid, Some(1));
        let s2 = store.get_summary(m2).unwrap();
        assert_eq!(s2.folder_id, a2_inbox);
        assert_eq!(s2.uid, Some(1));
        assert!(store.list_pending("a1").unwrap().is_empty());
        assert!(store.list_pending("a2").unwrap().is_empty());
    }
    service.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn http_batch_response_has_joined_warning_and_counts() {
    let (_dir, service, store) = new_service();
    add_account(&store, "a1", "a1@test.local");
    let inbox = add_folder(&store, "a1", "INBOX", FolderRole::Inbox, 0);
    let archive = add_folder(&store, "a1", "Archive", FolderRole::Archive, 1);
    let m1 = add_message(&store, "a1", inbox, Some(1), "一", 100);
    let m2 = add_message(&store, "a1", archive, Some(1), "二", 101);
    let router = http::router(service.clone());

    let (status, body) = http::call_local(
        &router,
        "POST",
        "/api/messages/flags",
        Some(json!({ "ids": [m1, m2, m1, m2, m1], "unread": false })),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["ok"], json!(true));
    assert_eq!(body["affected"], json!(2));
    let warnings = body["warnings"].as_array().expect("warnings 是数组");
    assert_eq!(warnings.len(), 2, "{body}");
    let joined = warnings
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect::<Vec<_>>()
        .join("；");
    assert_eq!(body["warning"], json!(joined));
    assert!(joined.contains("未连接"));

    // 没有提示时 warning 为 null，兼容旧调用方
    let local_only = add_message(&store, "a1", inbox, None, "本地", 103);
    let (status, body) = http::call_local(
        &router,
        "POST",
        "/api/messages/delete",
        Some(json!({ "ids": [local_only, local_only], "permanent": true })),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["ok"], json!(true));
    assert_eq!(body["affected"], json!(1));
    assert_eq!(body["warnings"], json!([]));
    assert_eq!(body["warning"], Value::Null);
    service.shutdown();
}
