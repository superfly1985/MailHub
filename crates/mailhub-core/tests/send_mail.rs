//! 只有附件、没有正文的邮件也能发送，并在本地「已发送」留一份。

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mailhub_core::address::Addr;
use mailhub_core::config::AppPaths;
use mailhub_core::error::{ErrorKind, Result};
use mailhub_core::mail::mime;
use mailhub_core::model::*;
use mailhub_core::secret::SecretStore;
use mailhub_core::service::Service;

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

/// 收到的一封原始邮件
fn fake_smtp() -> (u16, mpsc::Receiver<Vec<u8>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let _ = smtp_session(stream, tx);
            });
        }
    });
    (port, rx)
}

fn smtp_session(stream: TcpStream, tx: mpsc::Sender<Vec<u8>>) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut writer = stream;
    writer.write_all(b"220 mock ESMTP\r\n")?;
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let upper = line.trim().to_ascii_uppercase();
        let reply: &[u8] = if upper.starts_with("EHLO") || upper.starts_with("HELO") {
            b"250-mock\r\n250-AUTH PLAIN LOGIN\r\n250 8BITMIME\r\n"
        } else if upper.starts_with("AUTH") {
            b"235 2.7.0 Authentication successful\r\n"
        } else if upper.starts_with("DATA") {
            writer.write_all(b"354 End data\r\n")?;
            let mut raw = Vec::new();
            let mut buf = Vec::new();
            loop {
                buf.clear();
                if reader.read_until(b'\n', &mut buf)? == 0 {
                    break;
                }
                if buf == b".\r\n" || buf == b".\n" {
                    break;
                }
                // 还原点填充；测试附件是 base64，本身不会出现行首点
                if buf.starts_with(b"..") {
                    raw.extend_from_slice(&buf[1..]);
                } else {
                    raw.extend_from_slice(&buf);
                }
            }
            let _ = tx.send(raw);
            b"250 2.0.0 Ok: queued as MOCK0001\r\n"
        } else if upper.starts_with("QUIT") {
            writer.write_all(b"221 2.0.0 Bye\r\n")?;
            return Ok(());
        } else {
            b"250 2.1.0 Ok\r\n"
        };
        writer.write_all(reply)?;
    }
}

fn new_service() -> (tempfile::TempDir, Arc<Service>) {
    let dir = tempfile::tempdir().unwrap();
    let paths = Arc::new(AppPaths::with_root(dir.path().join("data")).unwrap());
    let service = Arc::new(Service::open_with_secrets(paths, Arc::new(MemStore::default())).unwrap());
    (dir, service)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sends_attachment_only_mail_and_saves_to_sent() {
    let (smtp_port, raw_rx) = fake_smtp();
    let (dir, service) = new_service();
    let server = ServerConf {
        host: "127.0.0.1".into(),
        port: smtp_port,
        security: Security::None,
        username: String::new(),
    };
    let account = service
        .save_account(&AccountInput {
            email: "me@test.local".into(),
            display_name: "我".into(),
            provider: "custom".into(),
            auth_code: Some("test-code".into()),
            imap: Some(ServerConf {
                port: 1,
                ..server.clone()
            }),
            smtp: Some(server),
            is_default: Some(true),
            enabled: Some(false),
            ..Default::default()
        })
        .unwrap();
    service
        .ctx()
        .store
        .upsert_folder(&account.id, "Sent", "Sent", FolderRole::Sent, "/", 0)
        .unwrap();

    let attachment = dir.path().join("项目材料.txt");
    std::fs::write(&attachment, b"attachment bytes").unwrap();
    let extra = dir.path().join("说明.txt");
    std::fs::write(&extra, b"extra").unwrap();

    let req = SendRequest {
        account_id: Some(account.id.clone()),
        to: vec![Addr::email_only("to@test.local")],
        subject: String::new(),
        html: Some(String::new()),
        text: Some(String::new()),
        attachments: vec![DraftAttachment {
            path: attachment.to_string_lossy().into_owned(),
            name: "项目材料.txt".into(),
            size: 16,
        }],
        ..Default::default()
    };
    let result = service.send(req).await.unwrap();
    assert!(result.saved_to_sent, "发送成功应写进本地已发送");

    let raw = raw_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let parsed = mime::parse_full(&raw).unwrap();
    assert_eq!(parsed.header.subject, "附件邮件：项目材料.txt");
    assert_eq!(parsed.body_text.trim(), "此邮件仅有附件项目材料.txt");
    assert_eq!(parsed.attachments.len(), 1);
    assert_eq!(parsed.attachments[0].filename, "项目材料.txt");
    assert_eq!(parsed.attachments[0].data, b"attachment bytes");

    // 用户写了标题时只补正文；多个附件按顿号连接
    let req = SendRequest {
        account_id: Some(account.id.clone()),
        to: vec![Addr::email_only("to@test.local")],
        subject: "自定义标题".into(),
        html: Some(String::new()),
        text: Some(String::new()),
        attachments: vec![
            DraftAttachment {
                path: attachment.to_string_lossy().into_owned(),
                name: "项目材料.txt".into(),
                size: 16,
            },
            DraftAttachment {
                path: extra.to_string_lossy().into_owned(),
                name: "说明.txt".into(),
                size: 5,
            },
        ],
        ..Default::default()
    };
    let result = service.send(req).await.unwrap();
    assert!(result.saved_to_sent);
    let raw = raw_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let parsed = mime::parse_full(&raw).unwrap();
    assert_eq!(parsed.header.subject, "自定义标题");
    assert_eq!(parsed.body_text.trim(), "此邮件仅有附件项目材料.txt、说明.txt");
    assert_eq!(parsed.attachments.len(), 2);

    // 正文和附件都空仍然拒绝
    let empty = service
        .send(SendRequest {
            account_id: Some(account.id.clone()),
            to: vec![Addr::email_only("to@test.local")],
            html: Some(String::new()),
            text: Some(String::new()),
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert_eq!(empty.kind(), ErrorKind::Config);
    assert!(empty.to_string().contains("请填写邮件内容或添加附件"), "{empty}");
}
