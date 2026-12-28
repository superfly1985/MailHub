//! 本地虚拟文件夹与本地收信规则：HTTP 接口、过滤、手动归类、同步线程自动触发。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mailhub_core::address::Addr;
use mailhub_core::config::AppPaths;
use mailhub_core::db::{NewMessage, Store};
use mailhub_core::error::Result;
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

#[path = "mock_imap/support.rs"]
#[allow(dead_code)]
mod support;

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

fn add_message(store: &Store, account_id: &str, folder_id: i64, uid: u32, subject: &str) -> i64 {
    store
        .upsert_message(&NewMessage {
            account_id: account_id.into(),
            folder_id,
            uid: Some(uid),
            message_id: Some(format!("<{uid}@{subject}@test.local>")),
            subject: subject.into(),
            from: Addr::new("发件人", "sender@test.local"),
            to: vec![Addr::new("我", "me@test.local")],
            date: uid as i64,
            unread: true,
            body_text: "正文内容".into(),
            downloaded: true,
            ..Default::default()
        })
        .unwrap()
        .0
}

fn account_input(mock: &support::Mock) -> AccountInput {
    AccountInput {
        email: "me@test.local".into(),
        display_name: "我".into(),
        provider: "custom".into(),
        auth_code: Some("test-code".into()),
        imap: Some(ServerConf {
            host: "127.0.0.1".into(),
            port: mock.port,
            security: Security::None,
            username: String::new(),
        }),
        smtp: Some(ServerConf {
            host: "127.0.0.1".into(),
            port: 1,
            security: Security::None,
            username: String::new(),
        }),
        idle_enabled: Some(true),
        poll_interval_secs: Some(15),
        initial_sync_days: Some(30),
        ..Default::default()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn http_local_folders_rules_and_message_membership_flow() {
    let (_dir, service, store) = new_service();
    add_account(&store, "a1", "me@test.local");
    let inbox = add_folder(&store, "a1", "INBOX", FolderRole::Inbox, 0);
    let m1 = add_message(&store, "a1", inbox, 1, "发票 一");
    let m2 = add_message(&store, "a1", inbox, 2, "周报 二");
    let router = http::router(service.clone());

    // 新建/更新本地文件夹 + 树形父子
    let (status, f) = http::call_local(
        &router,
        "POST",
        "/api/local-folders",
        Some(json!({ "name": " 工作 " })),
    )
    .await;
    assert_eq!(status, 200, "{f}");
    assert_eq!(f["name"], "工作");
    assert_eq!(f["parent_id"], Value::Null);
    assert_eq!(f["message_count"], 0);
    assert!(f["created_at"].as_i64().unwrap() > 0);
    let fid = f["id"].as_i64().unwrap();

    let (status, child) = http::call_local(
        &router,
        "POST",
        "/api/local-folders",
        Some(json!({ "name": "项目", "parent_id": fid })),
    )
    .await;
    assert_eq!(status, 200, "{child}");
    assert_eq!(child["parent_id"], fid);

    // 同级同名拒绝
    let (status, err) = http::call_local(
        &router,
        "POST",
        "/api/local-folders",
        Some(json!({ "name": "项目", "parent_id": fid })),
    )
    .await;
    assert_eq!(status, 422, "{err}");
    assert_eq!(err["kind"], "config");

    let (status, list) = http::call_local(&router, "GET", "/api/local-folders", None).await;
    assert_eq!(status, 200);
    assert_eq!(list.as_array().unwrap().len(), 2, "{list}");

    // 规则：字段缺省默认值、folder_ids 去重、sort 递增
    let (status, rule) = http::call_local(
        &router,
        "POST",
        "/api/rules",
        Some(json!({
            "name": " 发票规则 ",
            "enabled": true,
            "conditions": { "subject": " 发票 " },
            "folder_ids": [fid, fid]
        })),
    )
    .await;
    assert_eq!(status, 200, "{rule}");
    assert_eq!(rule["name"], "发票规则");
    assert_eq!(rule["enabled"], true);
    assert_eq!(rule["conditions"]["from"], "");
    assert_eq!(rule["conditions"]["to"], "");
    assert_eq!(rule["conditions"]["subject"], "发票");
    assert_eq!(rule["conditions"]["keywords"], "");
    assert_eq!(rule["conditions"]["has_attachments"], Value::Null);
    assert_eq!(rule["folder_ids"], json!([fid]));
    assert_eq!(rule["sort"], 0);
    assert!(rule["active_since"].as_i64().unwrap() > 0);
    let rule_id = rule["id"].as_i64().unwrap();

    // 无有效条件被拒
    let (status, err) = http::call_local(
        &router,
        "POST",
        "/api/rules",
        Some(json!({ "name": "空", "enabled": true, "conditions": {}, "folder_ids": [fid] })),
    )
    .await;
    assert_eq!(status, 422, "{err}");
    assert_eq!(err["kind"], "config");

    let (status, disabled) = http::call_local(
        &router,
        "POST",
        "/api/rules",
        Some(json!({
            "name": "周报规则",
            "enabled": false,
            "conditions": { "subject": "周报" },
            "folder_ids": [fid]
        })),
    )
    .await;
    assert_eq!(status, 200, "{disabled}");
    assert_eq!(disabled["sort"], 1);
    let disabled_id = disabled["id"].as_i64().unwrap();

    let (status, rules) = http::call_local(&router, "GET", "/api/rules", None).await;
    assert_eq!(status, 200);
    assert_eq!(rules.as_array().unwrap().len(), 2, "{rules}");

    // preview 只计算不写；POST /api/messages 支持 local_folder_id 过滤
    let (status, report) = http::call_local(
        &router,
        "POST",
        "/api/rules/apply",
        Some(json!({ "rule_id": rule_id, "preview": true })),
    )
    .await;
    assert_eq!(status, 200, "{report}");
    assert_eq!(report["matched"], 1);
    assert_eq!(report["added"], 1);
    assert_eq!(report["rules"][0]["rule_id"], rule_id);
    assert_eq!(report["rules"][0]["matched"], 1);
    assert_eq!(report["rules"][0]["added"], 1);

    let (status, page) = http::call_local(
        &router,
        "POST",
        "/api/messages",
        Some(json!({ "account_id": "a1", "local_folder_id": fid })),
    )
    .await;
    assert_eq!(status, 200, "{page}");
    assert_eq!(page["total"], 0, "preview 不能写库: {page}");

    // 正式应用
    let (status, report) = http::call_local(
        &router,
        "POST",
        "/api/rules/apply",
        Some(json!({ "rule_id": rule_id, "preview": false })),
    )
    .await;
    assert_eq!(status, 200, "{report}");
    assert_eq!(report["matched"], 1);
    assert_eq!(report["added"], 1);

    // GET 和 POST 都能按本地文件夹筛选
    let (status, page_get) = http::call_local(
        &router,
        "GET",
        &format!("/api/messages?account_id=a1&local_folder_id={fid}"),
        None,
    )
    .await;
    assert_eq!(status, 200, "{page_get}");
    assert_eq!(page_get["total"], 1, "{page_get}");
    assert_eq!(page_get["messages"][0]["id"], m1);

    // 手动归类：重复 id 去重，已经存在的归类不重复计数
    let (status, r) = http::call_local(
        &router,
        "POST",
        "/api/messages/local-folders",
        Some(json!({ "ids": [m1, m2, m2], "folder_id": fid, "add": true })),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    assert_eq!(r["ok"], true);
    assert_eq!(r["affected"], 1, "{r}");

    let (status, r) = http::call_local(
        &router,
        "POST",
        "/api/messages/local-folders",
        Some(json!({ "ids": [m2], "folder_id": fid, "add": false })),
    )
    .await;
    assert_eq!(status, 200, "{r}");
    assert_eq!(r["affected"], 1);

    // 无效邮件 id 报错且前面有效的 id 也不能被改
    let (status, err) = http::call_local(
        &router,
        "POST",
        "/api/messages/local-folders",
        Some(json!({ "ids": [m2, 999_999], "folder_id": fid, "add": true })),
    )
    .await;
    assert_eq!(status, 404, "{err}");
    let (_, page) = http::call_local(
        &router,
        "POST",
        "/api/messages",
        Some(json!({ "account_id": "a1", "local_folder_id": fid })),
    )
    .await;
    assert_eq!(page["total"], 1, "无效 id 不能造成部分修改: {page}");

    // 手动调用可以把停用规则应用到已有邮件
    let (status, report) = http::call_local(
        &router,
        "POST",
        "/api/rules/apply",
        Some(json!({ "rule_id": disabled_id })),
    )
    .await;
    assert_eq!(status, 200, "{report}");
    assert_eq!(report["matched"], 1);
    assert_eq!(report["added"], 1);
    let (_, page) = http::call_local(
        &router,
        "POST",
        "/api/messages",
        Some(json!({ "account_id": "a1", "local_folder_id": fid })),
    )
    .await;
    assert_eq!(page["total"], 2, "{page}");

    // 删除规则和文件夹：邮件还在，归类关系 cascades 清掉
    let (status, ok) = http::call_local(&router, "DELETE", &format!("/api/rules/{rule_id}"), None).await;
    assert_eq!(status, 200, "{ok}");
    assert_eq!(ok["ok"], true);
    let (status, ok) = http::call_local(&router, "DELETE", &format!("/api/local-folders/{fid}"), None).await;
    assert_eq!(status, 200, "{ok}");
    assert_eq!(ok["ok"], true);

    let (status, folders) = http::call_local(&router, "GET", "/api/local-folders", None).await;
    assert_eq!(status, 200);
    assert!(folders.as_array().unwrap().is_empty(), "{folders}");
    let (status, page) = http::call_local(
        &router,
        "POST",
        "/api/messages",
        Some(json!({ "account_id": "a1" })),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(page["total"], 2, "删本地文件夹不能删邮件: {page}");
    service.shutdown();
}

async fn wait_until(what: &str, service: &Service, mock: &support::Mock, mut cond: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while !cond() {
        assert!(
            std::time::Instant::now() < deadline,
            "等待超时: {what}\n状态={:?}\n服务器收到={:#?}",
            service.statuses(),
            mock.log()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn worker_applies_rules_only_to_incremental_new_mail() {
    let mock = support::Mock::start(&["旧邮件"]);
    let (_dir, service, store) = new_service();

    let folder = service
        .save_local_folder(&LocalFolderInput {
            id: None,
            name: "自动归类".into(),
            parent_id: None,
        })
        .unwrap();
    let rule = service
        .save_rule(&LocalRuleInput {
            id: None,
            name: "匹配邮件".into(),
            enabled: true,
            conditions: RuleConditions {
                subject: "邮件".into(),
                ..Default::default()
            },
            folder_ids: vec![folder.id],
        })
        .unwrap();
    assert!(rule.active_since > 0);

    let account = service.save_account(&account_input(&mock)).unwrap();
    wait_until("首次同步完成并进入空闲", &service, &mock, || {
        service.sync_manager().status(&account.id).state == AccountState::Idle
    })
    .await;

    let folders = service.list_folders(&account.id).unwrap();
    let inbox = folders.iter().find(|f| f.role == FolderRole::Inbox).unwrap();
    let inbox_page = service
        .list_messages(&MsgFilter {
            account_id: Some(account.id.clone()),
            folder_id: Some(inbox.id),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(inbox_page.total, 1);
    let old_id = inbox_page.messages[0].id;

    // 首次同步的旧邮件即使条件命中，也不能自动套规则
    let initial_local = service
        .list_messages(&MsgFilter {
            local_folder_id: Some(folder.id),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(initial_local.total, 0, "首次同步不触发规则");

    // 增量新到一封邮件：正文保存后自动套规则
    mock.push_new_mail();
    wait_until("新邮件入库并归入本地文件夹", &service, &mock, || {
        service
            .list_messages(&MsgFilter {
                local_folder_id: Some(folder.id),
                ..Default::default()
            })
            .map(|p| p.total == 1)
            .unwrap_or(false)
    })
    .await;

    let matched = service
        .list_messages(&MsgFilter {
            local_folder_id: Some(folder.id),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(matched.messages[0].subject, "新到的邮件");
    assert_ne!(matched.messages[0].id, old_id);
    let source: String = store
        .lock()
        .query_row(
            "SELECT source FROM message_local_folders WHERE message_id = ?1 AND folder_id = ?2",
            rusqlite::params![matched.messages[0].id, folder.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(source, "rule");
    service.shutdown();
}
