//! SMTP 的两种连接顺序：465 端口由客户端先发 TLS 握手，明文端口由服务器先发问候。

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::time::Duration;

use mailhub_core::mail::smtp::SmtpClient;
use mailhub_core::model::{Security, TlsMode};

const WAIT: Duration = Duration::from_secs(10);
/// TLS 记录类型：handshake
const TLS_HANDSHAKE: u8 = 0x16;

#[test]
fn implicit_tls_client_speaks_first() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let first = listener.accept().ok().and_then(|(mut s, _)| first_byte(&mut s));
        let _ = tx.send(first);
    });
    // 对方不是 TLS 服务器，握手必然失败；要紧的是客户端没有干等明文问候，而是先发了握手
    assert!(SmtpClient::connect("127.0.0.1", port, Security::Ssl, TlsMode::Strict).is_err());
    let first = rx.recv_timeout(WAIT).unwrap();
    assert_eq!(first, Some(TLS_HANDSHAKE), "465 端口应该由客户端先发 TLS 握手");
}

#[test]
fn plaintext_server_greets_first() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let session = listener.accept().and_then(|(s, _)| plain_session(s));
        let _ = tx.send(session);
    });
    let client = SmtpClient::connect("127.0.0.1", port, Security::None, TlsMode::Strict).unwrap();
    client.quit();
    let first_command = rx.recv_timeout(WAIT).unwrap().unwrap();
    assert_eq!(first_command, "EHLO MailHub");
}

fn first_byte(s: &mut TcpStream) -> Option<u8> {
    s.set_read_timeout(Some(WAIT)).ok()?;
    let mut b = [0u8; 1];
    s.read(&mut b).ok()?;
    Some(b[0])
}

/// 明文 SMTP 的一轮：问候 → EHLO → QUIT；返回客户端发来的第一条命令
fn plain_session(mut s: TcpStream) -> std::io::Result<String> {
    let mut io = BufReader::new(s.try_clone()?);
    s.write_all(b"220 mock ESMTP\r\n")?;
    let mut cmd = String::new();
    io.read_line(&mut cmd)?;
    s.write_all(b"250 mock\r\n")?;
    let mut quit = String::new();
    io.read_line(&mut quit)?;
    s.write_all(b"221 bye\r\n")?;
    Ok(cmd.trim_end().to_string())
}
