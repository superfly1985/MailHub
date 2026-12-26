//! 不登录，只验证各家服务商的 IMAP / SMTP 能连上、TLS 握手能过、服务器有响应。
//! 用法：`cargo run -p mailhub-core --example provider_smoke [163 qq sina ...]`，不给参数就全部跑一遍。

use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};

use mailhub_core::error::{Error, ErrorKind, Result};
use mailhub_core::mail::{smtp::SmtpClient, tls};
use mailhub_core::model::{Security, TlsMode};
use mailhub_core::providers::{self, Preset};

fn mode_name(mode: TlsMode) -> &'static str {
    match mode {
        TlsMode::Strict => "严格",
        TlsMode::Compat => "兼容",
        TlsMode::Insecure => "不校验",
    }
}

/// 严格模式下证书校验不过（网易节点池的证书名称对不上）就换「兼容」再试一次，并记下用的是哪种
fn try_modes<T>(f: impl Fn(TlsMode) -> Result<T>) -> Result<(TlsMode, T)> {
    match f(TlsMode::Strict) {
        Ok(v) => Ok((TlsMode::Strict, v)),
        Err(e) if matches!(e.kind(), ErrorKind::Cert) => {
            println!("   严格模式: {e}");
            f(TlsMode::Compat).map(|v| (TlsMode::Compat, v))
        }
        Err(e) => Err(e),
    }
}

/// 读一行并去掉行尾换行；对端关闭返回 None
fn line_of(io: &mut impl BufRead) -> Result<Option<String>> {
    let mut raw = Vec::new();
    if io.read_until(b'\n', &mut raw)? == 0 {
        return Ok(None);
    }
    Ok(Some(String::from_utf8_lossy(&raw).trim_end().to_string()))
}

/// 连上、读问候、问 CAPABILITY、正常退出。登录之前的命令不需要账号
fn imap_roundtrip(host: &str, port: u16, mode: TlsMode) -> Result<String> {
    let tcp = tls::connect_tcp(host, port, tls::CONNECT_TIMEOUT)?;
    tcp.set_read_timeout(Some(Duration::from_secs(20)))?;
    let mut io = BufReader::new(tls::handshake(tcp, host, mode)?);
    let greeting = line_of(&mut io)?.unwrap_or_default();
    if greeting.starts_with("* BYE") || !greeting.starts_with("*") {
        return Err(Error::network(format!("问候异常: {greeting}")));
    }
    io.get_mut().write_all(b"a1 CAPABILITY\r\n")?;
    io.get_mut().flush()?;
    let mut caps = String::new();
    loop {
        let Some(line) = line_of(&mut io)? else {
            return Err(Error::protocol("CAPABILITY 还没回完就断开了"));
        };
        if let Some(rest) = line.strip_prefix("* CAPABILITY ") {
            caps = rest.to_string();
        }
        if line.starts_with("a1 ") {
            if !line.starts_with("a1 OK") {
                return Err(Error::protocol(format!("CAPABILITY 被拒绝: {line}")));
            }
            break;
        }
    }
    let _ = io.get_mut().write_all(b"a2 LOGOUT\r\n");
    let _ = io.get_mut().flush();
    Ok(caps)
}

/// 连上、读问候、EHLO、正常退出；返回服务器支持的登录方式
fn smtp_roundtrip(host: &str, port: u16, mode: TlsMode) -> Result<Vec<String>> {
    let client = SmtpClient::connect(host, port, Security::Ssl, mode)?;
    let auths: Vec<String> = client
        .extensions()
        .iter()
        .filter_map(|e| e.strip_prefix("auth "))
        .flat_map(|s| s.split_whitespace())
        .map(String::from)
        .collect();
    client.quit();
    Ok(auths)
}

fn has(caps: &str, name: &str) -> bool {
    caps.split_whitespace().any(|c| c.eq_ignore_ascii_case(name))
}

fn run(p: &Preset) -> usize {
    let t = Instant::now();
    let (mode, caps) = match try_modes(|m| imap_roundtrip(p.imap_host, p.imap_port, m)) {
        Ok(v) => v,
        Err(e) => {
            println!("   IMAP  失败: {e}");
            return 1;
        }
    };
    println!(
        "   IMAP  {:<5} {:>5}ms  {}  IDLE={} ID={} UIDPLUS={} MOVE={}",
        mode_name(mode),
        t.elapsed().as_millis(),
        p.imap_host,
        has(&caps, "IDLE") as u8,
        has(&caps, "ID") as u8,
        has(&caps, "UIDPLUS") as u8,
        has(&caps, "MOVE") as u8,
    );
    let t = Instant::now();
    match try_modes(|m| smtp_roundtrip(p.smtp_host, p.smtp_port, m)) {
        Ok((mode, auths)) => println!(
            "   SMTP  {:<5} {:>5}ms  {}  AUTH={}",
            mode_name(mode),
            t.elapsed().as_millis(),
            p.smtp_host,
            auths.join(" ")
        ),
        Err(e) => {
            println!("   SMTP  失败: {e}");
            return 1;
        }
    }
    0
}

fn main() {
    let wanted: Vec<String> = std::env::args().skip(1).collect();
    let mut failures = 0;
    for p in providers::PRESETS.iter().filter(|p| wanted.is_empty() || wanted.iter().any(|w| w == p.id)) {
        println!("== {}", p.name);
        failures += run(p);
    }
    if failures > 0 {
        std::process::exit(1);
    }
}
