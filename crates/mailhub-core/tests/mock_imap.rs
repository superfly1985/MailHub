//! 用一个最小的假 IMAP 服务器把同步引擎端到端跑一遍：
//! 连接 → 列目录 → 收邮件头和正文 → IDLE 被新邮件叫醒 → 标记 / 删除 → 离线操作回放。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mailhub_core::config::AppPaths;
use mailhub_core::error::Result;
use mailhub_core::model::*;
use mailhub_core::secret::SecretStore;
use mailhub_core::service::Service;

// ---------- 内存凭据库（测试不碰系统凭据管理器） ----------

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
mod support;

use support::Mock;

// ---------- 测试 ----------

async fn wait_until(what: &str, service: &Service, mock: &Mock, mut cond: impl FnMut() -> bool) {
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

/// 先订阅事件，再触发新邮件，然后等到"新邮件"通知
async fn next_new_messages(service: &Service, mock: &Mock, inject: impl FnOnce()) -> Vec<MessageSummary> {
    let mut events = service.subscribe();
    inject();
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        let ev = match tokio::time::timeout(left, events.recv()).await {
            Ok(Ok(ev)) => ev,
            other => panic!("等新邮件通知超时: {other:?} 状态={:?} 服务器收到={:?}", service.statuses(), mock.log()),
        };
        if let Event::NewMessages { messages, .. } = ev {
            return messages;
        }
    }
}

fn account_input(mock: &Mock) -> AccountInput {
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
async fn end_to_end_sync() {
    let mock = Mock::start(&["第一封", "第二封"]);
    let dir = tempfile::tempdir().unwrap();
    let paths = Arc::new(AppPaths::with_root(dir.path().join("data")).unwrap());
    let service = Service::open_with_secrets(paths, Arc::new(MemStore::default())).unwrap();
    let account = service.save_account(&account_input(&mock)).unwrap();
    assert!(service.sync_manager().running(&account.id));

    // 连上、同步完进入空闲
    wait_until("连上并同步完", &service, &mock, || {
        service.sync_manager().status(&account.id).state == AccountState::Idle
    })
    .await;

    let folders = service.list_folders(&account.id).unwrap();
    let inbox = folders.iter().find(|f| f.role == FolderRole::Inbox).expect("有收件箱");
    assert!(folders.iter().any(|f| f.role == FolderRole::Trash));
    assert!(folders.iter().any(|f| f.role == FolderRole::Sent));

    let filter = |folder_id: i64| MsgFilter {
        account_id: Some(account.id.clone()),
        folder_id: Some(folder_id),
        ..Default::default()
    };
    let page = service.list_messages(&filter(inbox.id)).unwrap();
    assert_eq!(page.total, 2, "{:?} / {:?}", page.messages, mock.log());
    assert_eq!(page.messages[0].subject, "第二封");
    assert!(page.messages[0].downloaded, "新邮件的正文应随头信息一起下载");
    let detail = service.get_detail(page.messages[0].id).unwrap();
    assert_eq!(detail.body_text.trim(), "这是第 2 封邮件的正文");
    assert_eq!(detail.summary.from_name, "发件人2");
    assert!(detail.eml_available);
    assert!(
        service.list_contacts(None, None).unwrap().iter().any(|c| c.email == "sender1@example.com"),
        "收到的发件人自动进通讯录"
    );

    // 标已读 → 服务器收到 STORE
    let result = service.set_flags(&[page.messages[0].id], Some(false), None).await.unwrap();
    assert!(result.warnings.is_empty(), "在线操作不该有提示: {:?}", result.warnings);
    assert_eq!(result.affected, 1);
    assert!(mock.saw("UID STORE 2 +FLAGS (\\Seen)"), "{:?}", mock.log());
    assert!(service.ctx().store.list_pending(&account.id).unwrap().is_empty(), "服务器做完就销账");

    // 新邮件：IDLE 被叫醒，界面收到通知
    let fresh = next_new_messages(&service, &mock, || mock.push_new_mail()).await;
    assert_eq!(fresh.len(), 1);
    assert_eq!(fresh[0].subject, "新到的邮件");
    wait_until("新邮件入库", &service, &mock, || {
        service.list_messages(&filter(inbox.id)).unwrap().total == 3
    })
    .await;

    // 删除 = 移到已删除：本地立刻挪，服务器收到 MOVE
    let trash = folders.iter().find(|f| f.role == FolderRole::Trash).unwrap();
    service.delete_messages(&[fresh[0].id], false).await.unwrap();
    assert_eq!(service.list_messages(&filter(trash.id)).unwrap().total, 1);
    wait_until("服务器收到 MOVE", &service, &mock, || mock.saw("UID MOVE 3")).await;
    assert_eq!(mock.count("Trash"), 1, "邮件真的挪到了已删除");
    assert_eq!(mock.count("INBOX"), 2);

    // 彻底删除
    let in_trash = service.list_messages(&filter(trash.id)).unwrap().messages[0].id;
    service.delete_messages(&[in_trash], true).await.unwrap();
    assert_eq!(service.list_messages(&filter(trash.id)).unwrap().total, 0);
    wait_until("服务器收到 EXPUNGE", &service, &mock, || mock.saw("UID EXPUNGE")).await;
    assert!(mock.saw("+FLAGS.SILENT (\\Deleted)"));
    assert_eq!(mock.count("Trash"), 0, "服务器上也删掉了");

    // 离线时的操作先记账，重连后回放
    service.sync_manager().stop(&account.id);
    let second = service.list_messages(&filter(inbox.id)).unwrap().messages[0].id;
    let result = service.set_flags(&[second], Some(true), None).await.unwrap();
    assert!(result.warning().is_some_and(|w| w.contains("未连接")), "{:?}", result.warnings);
    assert_eq!(result.affected, 1);
    assert_eq!(service.ctx().store.list_pending(&account.id).unwrap().len(), 1);
    service.sync_manager().start(&account.id);
    wait_until("重连后回到空闲", &service, &mock, || {
        service.sync_manager().status(&account.id).state == AccountState::Idle
    })
    .await;
    wait_until("离线操作回放完", &service, &mock, || {
        service.ctx().store.list_pending(&account.id).unwrap().is_empty()
    })
    .await;
    assert!(mock.saw("UID STORE 2 -FLAGS (\\Seen)"));
    assert!(service.get_detail(second).unwrap().summary.unread, "服务器回写的标记以服务器为准");

    service.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_account_reports_both_sides() {
    let mock = Mock::start(&[]);
    let dir = tempfile::tempdir().unwrap();
    let paths = Arc::new(AppPaths::with_root(dir.path().join("data")).unwrap());
    let service = Service::open_with_secrets(paths, Arc::new(MemStore::default())).unwrap();
    let result = service.test_account(&account_input(&mock)).await.unwrap();
    assert_eq!(result.imap, None, "IMAP 应该能连上");
    assert!(result.smtp.is_some(), "SMTP 端口不通，应该报出来");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_saved_account_by_id() {
    let mock = Mock::start(&[]);
    let dir = tempfile::tempdir().unwrap();
    let paths = Arc::new(AppPaths::with_root(dir.path().join("data")).unwrap());
    let service = Service::open_with_secrets(paths, Arc::new(MemStore::default())).unwrap();
    let mut input = account_input(&mock);
    input.enabled = Some(false);
    input.idle_enabled = Some(false);
    let account = service.save_account(&input).unwrap();

    // MCP 添加账号后只传 id 测试连接
    let result = service
        .test_account(&AccountInput { id: Some(account.id.clone()), ..Default::default() })
        .await
        .unwrap();
    assert_eq!(result.imap, None, "只传 id 也要能用已保存的账号和授权码连上 IMAP");
    assert!(result.smtp.is_some(), "SMTP 端口不通，应该报出来");
    service.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn malformed_bodystructure_does_not_break_sync() {
    let mock = Mock::start(&["正常邮件", "结构异常"]);
    mock.state.lock().unwrap().folders[0].1[1].bad_structure = true;
    let dir = tempfile::tempdir().unwrap();
    let paths = Arc::new(AppPaths::with_root(dir.path().join("data")).unwrap());
    let service = Service::open_with_secrets(paths, Arc::new(MemStore::default())).unwrap();
    let account = service.save_account(&account_input(&mock)).unwrap();
    wait_until("带非法 BODYSTRUCTURE 的邮箱也能同步完", &service, &mock, || {
        service.sync_manager().status(&account.id).state == AccountState::Idle
    })
    .await;

    let folders = service.list_folders(&account.id).unwrap();
    let inbox = folders.iter().find(|f| f.role == FolderRole::Inbox).unwrap();
    let page = service.list_messages(&MsgFilter {
        account_id: Some(account.id.clone()),
        folder_id: Some(inbox.id),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(page.total, 2, "{:?}", mock.log());
    assert!(page.messages.iter().all(|m| m.downloaded), "两封正文都该下载");
    assert!(
        !mock.log().iter().any(|c| c.contains("BODYSTRUCTURE")),
        "小邮件不需要请求 BODYSTRUCTURE，避免被非法结构卡死: {:?}",
        mock.log()
    );
    service.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn malformed_bodystructure_on_large_mail_falls_back_to_full_download() {
    let mock = Mock::start(&[]);
    let mut raw = support::raw_mail(1, "大邮件").replace(
        "Content-Transfer-Encoding: base64",
        "Content-Transfer-Encoding: 8bit",
    );
    raw.push_str(&"x".repeat(2_100_000));
    mock.state.lock().unwrap().folders[0].1.push(support::Mail {
        uid: 1,
        raw,
        seen: false,
        bad_structure: true,
    });
    let dir = tempfile::tempdir().unwrap();
    let paths = Arc::new(AppPaths::with_root(dir.path().join("data")).unwrap());
    let service = Service::open_with_secrets(paths, Arc::new(MemStore::default())).unwrap();
    let account = service.save_account(&account_input(&mock)).unwrap();
    wait_until("大邮件结构非法时回退整封下载并同步完", &service, &mock, || {
        service.sync_manager().status(&account.id).state == AccountState::Idle
    })
    .await;

    let folders = service.list_folders(&account.id).unwrap();
    let inbox = folders.iter().find(|f| f.role == FolderRole::Inbox).unwrap();
    let page = service.list_messages(&MsgFilter {
        account_id: Some(account.id.clone()),
        folder_id: Some(inbox.id),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(page.total, 1);
    assert!(page.messages[0].downloaded, "回退后正文应该已整封下载: {:?}", mock.log());
    assert!(mock.saw("BODYSTRUCTURE"), "大邮件应先尝试请求结构: {:?}", mock.log());
    assert!(mock.saw("BODY.PEEK[]"), "结构不可用时改走整封下载: {:?}", mock.log());
    service.shutdown();
}
