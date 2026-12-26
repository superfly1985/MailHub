//! 本机假邮件服务器（IMAP + SMTP）：不连真实邮箱也能把 MailHub 的收发流程整个跑一遍。
//!
//! ```text
//! cargo run -p mailhub-core --example mock_servers
//! ```
//!
//! IMAP 在 `127.0.0.1:41993`，SMTP 在 `127.0.0.1:41025`，账号密码随便填。
//! 收件箱里预先放了 112 封邮件（最近一年）。在终端里敲一下回车，就往收件箱投一封新邮件。
//! 发出去的信存到 `%TEMP%\mailhub-mock\sent\`（可用环境变量 `MAILHUB_MOCK_OUT` 改）。

#[path = "mock_servers/seed.rs"]
mod seed;

#[path = "../tests/mock_imap/support.rs"]
#[allow(dead_code)]
mod support;

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::Local;

pub const IMAP_ADDR: &str = "127.0.0.1:41993";
pub const SMTP_ADDR: &str = "127.0.0.1:41025";

fn main() {
    let out_dir: PathBuf = std::env::var_os("MAILHUB_MOCK_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("mailhub-mock").join("sent"));
    std::fs::create_dir_all(&out_dir).expect("创建发件目录");

    let mock = support::Mock::start_on(IMAP_ADDR, &[]);
    {
        let mut st = mock.state.lock().unwrap();
        st.folders[0].1 = seed::inbox(Local::now());
    }
    println!("IMAP {IMAP_ADDR}   SMTP {SMTP_ADDR}   （账号、密码随便填）");
    println!("发出去的信存到 {}", out_dir.display());
    println!("敲回车投递一封新邮件，Ctrl+C 退出");
    std::thread::spawn(move || serve_smtp(out_dir));

    // 设了 MAILHUB_MOCK_DROP_SECS=N 就每 N 秒自动投一封，用来看新邮件通知
    let every: u64 = std::env::var("MAILHUB_MOCK_DROP_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    if every > 0 {
        let mock = mock.clone();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(every));
                mock.push_new_mail();
            }
        });
    }

    let stdin = std::io::stdin();
    for line in stdin.lock().lines().map_while(Result::ok) {
        match line.trim() {
            "q" | "quit" | "exit" => break,
            _ => mock.push_new_mail(),
        }
    }
    // 没有终端可读（后台运行）时 stdin 一开始就是关的：一直待着
    loop {
        std::thread::park();
    }
}

fn serve_smtp(out_dir: PathBuf) {
    let listener = match TcpListener::bind(SMTP_ADDR) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("SMTP 端口监听失败 {SMTP_ADDR}: {e}（是不是已经开着一个？）");
            return;
        }
    };
    let counter = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming().flatten() {
        let out_dir = out_dir.clone();
        let counter = counter.clone();
        std::thread::spawn(move || smtp_session(stream, &out_dir, &counter));
    }
}

/// 一次 SMTP 会话：EHLO → AUTH → MAIL / RCPT / DATA → QUIT
fn smtp_session(stream: TcpStream, out_dir: &PathBuf, counter: &AtomicUsize) {
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });
    let mut w = stream;
    if w.write_all(b"220 mock ESMTP ready\r\n").is_err() {
        return;
    }
    let mut buffer = String::new();
    loop {
        buffer.clear();
        if reader.read_line(&mut buffer).unwrap_or(0) == 0 {
            return;
        }
        let line = buffer.trim_end_matches(['\r', '\n']).to_string();
        let upper = line.to_ascii_uppercase();
        let reply: &str = if upper.starts_with("EHLO") || upper.starts_with("HELO") {
            "250-mock\r\n250-AUTH PLAIN LOGIN\r\n250 8BITMIME\r\n"
        } else if upper.starts_with("AUTH") {
            // 只认 AUTH PLAIN（客户端会优先用它）
            "235 2.7.0 Authentication successful\r\n"
        } else if upper.starts_with("DATA") {
            if w.write_all(b"354 End data with <CR><LF>.<CR><LF>\r\n").is_err() {
                return;
            }
            let Some(raw) = read_data(&mut reader) else {
                return;
            };
            let n = counter.fetch_add(1, Ordering::SeqCst) + 1;
            let path = out_dir.join(format!("{n:04}.eml"));
            let _ = std::fs::write(&path, &raw);
            println!("SMTP 收到第 {n} 封信，{} 字节，已存 {}", raw.len(), path.display());
            "250 2.0.0 Ok: queued as MOCK000{n}\r\n"
        } else if upper.starts_with("QUIT") {
            let _ = w.write_all(b"221 2.0.0 Bye\r\n");
            return;
        } else if upper.starts_with("MAIL FROM") || upper.starts_with("RCPT TO") || upper.starts_with("RSET") || upper.starts_with("NOOP") {
            "250 2.1.0 Ok\r\n"
        } else {
            "502 5.5.1 Command not implemented\r\n"
        };
        if w.write_all(reply.as_bytes()).is_err() {
            return;
        }
    }
}

/// 读到单独一行的 `.` 为止，把 dot-stuffing 还原。按字节读：正文可能是没编码的 8 位中文
fn read_data(reader: &mut BufReader<TcpStream>) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut line = Vec::new();
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line).ok()? == 0 {
            return None;
        }
        if line == b".\r\n" || line == b".\n" {
            return Some(out);
        }
        if line.starts_with(b"..") {
            out.extend_from_slice(&line[1..]);
        } else {
            out.extend_from_slice(&line);
        }
    }
}
