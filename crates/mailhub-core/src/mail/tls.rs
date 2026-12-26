//! TCP / TLS 连接。TLS 用系统库，不限制协议版本，由系统和服务器协商。

use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use native_tls::TlsStream;

use super::wake::SockTimeout;
#[cfg(test)]
use crate::error::ErrorKind;
use crate::error::{Error, Result};
use crate::model::TlsMode;

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// 一条命令从发出到收到完整响应的最长时间
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(120);
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(60);

/// 明文或 TLS 两种底层连接，对外表现一致。
pub enum Conn {
    Plain(TcpStream),
    Tls(TlsStream<TcpStream>),
}

impl Read for Conn {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Conn::Plain(s) => s.read(buf),
            Conn::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Conn {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Conn::Plain(s) => s.write(buf),
            Conn::Tls(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Conn::Plain(s) => s.flush(),
            Conn::Tls(s) => s.flush(),
        }
    }
}

impl SockTimeout for Conn {
    fn sock_read_timeout(&mut self, d: Option<Duration>) -> io::Result<()> {
        match self {
            Conn::Plain(s) => s.set_read_timeout(d),
            Conn::Tls(s) => s.get_ref().set_read_timeout(d),
        }
    }
}

pub fn build_connector(mode: TlsMode) -> Result<native_tls::TlsConnector> {
    let mut builder = native_tls::TlsConnector::builder();
    // 不设最低版本：新浪等老服务器只有 TLS1.0/1.1 时代的套件，系统库能协商就用
    builder.min_protocol_version(None);
    match mode {
        TlsMode::Strict => {}
        // 网易 imap.163.com 是节点池，个别节点会回 *.yeah.net 的证书，只放宽域名校验
        TlsMode::Compat => {
            builder.danger_accept_invalid_hostnames(true);
        }
        TlsMode::Insecure => {
            builder.danger_accept_invalid_hostnames(true);
            builder.danger_accept_invalid_certs(true);
        }
    }
    builder
        .build()
        .map_err(|e| Error::cert(format!("初始化 TLS 失败: {e}")))
}

pub fn connect_tcp(host: &str, port: u16, timeout: Duration) -> Result<TcpStream> {
    let addrs: Vec<_> = (host, port)
        .to_socket_addrs()
        .map_err(|e| Error::network(format!("解析域名失败 {host}: {e}")))?
        .collect();
    if addrs.is_empty() {
        return Err(Error::network(format!("域名 {host} 没有解析到地址")));
    }
    let mut last: Option<std::io::Error> = None;
    for a in addrs {
        match TcpStream::connect_timeout(&a, timeout) {
            Ok(s) => {
                let _ = s.set_nodelay(true);
                s.set_read_timeout(Some(COMMAND_TIMEOUT))?;
                s.set_write_timeout(Some(WRITE_TIMEOUT))?;
                return Ok(s);
            }
            Err(e) => last = Some(e),
        }
    }
    Err(Error::network(format!(
        "连接 {host}:{port} 失败: {}",
        last.map(|e| e.to_string()).unwrap_or_default()
    )))
}

pub fn handshake(stream: TcpStream, host: &str, mode: TlsMode) -> Result<TlsStream<TcpStream>> {
    let connector = build_connector(mode)?;
    match connector.connect(host, stream) {
        Ok(s) => Ok(s),
        Err(native_tls::HandshakeError::Failure(e)) => Err(classify_tls_error(&e, host)),
        Err(native_tls::HandshakeError::WouldBlock(_)) => {
            Err(Error::network(format!("TLS 握手超时 {host}")))
        }
    }
}

/// 把系统 TLS 库的错误翻译成用户能看懂、程序能分类的提示。
/// Windows 上 SChannel 的错误码藏在最底层 io::Error 的 raw_os_error 里。
pub fn classify_tls_error(e: &native_tls::Error, host: &str) -> Error {
    classify_tls_failure(error_code(e), &e.to_string(), host)
}

/// 握手失败的分类逻辑拆出来（不依赖 native_tls::Error 才能测）。
/// 注意"服务器握手途中断开"不是证书错误：新浪掐掉空闲连接后快速重连经常被它临时拒收，
/// 按证书错会等 30 分钟，按网络错走指数退避几十秒就能恢复。
fn classify_tls_failure(code: Option<i32>, text: &str, host: &str) -> Error {
    const CN_NO_MATCH: i32 = 0x800B010F_u32 as i32;
    const UNTRUSTED_ROOT: i32 = 0x800B0100_u32 as i32;
    const SEC_E_UNSUPPORTED_FUNCTION: i32 = 0x80090326_u32 as i32;
    const SEC_E_ALGORITHM_MISMATCH: i32 = 0x80090331_u32 as i32;

    match code {
        Some(CN_NO_MATCH) => Error::cert(format!(
            "{host} 返回的证书名称不匹配（网易节点池常见）。把该账号的 TLS 模式改成「兼容」即可"
        )),
        Some(UNTRUSTED_ROOT) => Error::cert(format!("{host} 的证书不受本机信任（{text}）")),
        Some(SEC_E_UNSUPPORTED_FUNCTION) | Some(SEC_E_ALGORITHM_MISMATCH) => Error::cert(format!(
            "{host} 只支持老版本 TLS 的加密套件，本机系统未开启（{text}）"
        )),
        _ => {
            let lower = text.to_ascii_lowercase();
            if lower.contains("unexpected eof")
                || lower.contains("connection reset")
                || lower.contains("broken pipe")
            {
                Error::network(format!(
                    "{host} 在 TLS 握手时断开了连接（服务器临时拒绝，稍后自动重试）"
                ))
            } else if lower.contains("certificate") || lower.contains("证书") || lower.contains("handshake") {
                Error::cert(format!("TLS 握手失败 {host}: {text}"))
            } else {
                Error::network(format!("TLS 连接 {host} 失败: {text}"))
            }
        }
    }
}

fn error_code(e: &native_tls::Error) -> Option<i32> {
    let mut cur: &dyn std::error::Error = e;
    loop {
        if let Some(io) = cur.downcast_ref::<std::io::Error>() {
            return io.raw_os_error();
        }
        cur = cur.source()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    // 服务器握手途中断开是临时故障，必须归网络错误走短退避，不能当证书错误等半小时
    fn eof_during_handshake_is_network_not_cert() {
        let e = classify_tls_failure(None, "unexpected EOF during handshake", "imap.sina.com");
        assert_eq!(e.kind(), ErrorKind::Network);
        assert!(!e.to_string().contains("证书"));
    }

    #[test]
    fn genuine_cert_errors_stay_cert() {
        let e = classify_tls_failure(
            Some(0x800B010F_u32 as i32),
            "证书名称不匹配",
            "imap.163.com",
        );
        assert_eq!(e.kind(), ErrorKind::Cert);
        let e = classify_tls_failure(None, "certificate verify failed", "imap.qq.com");
        assert_eq!(e.kind(), ErrorKind::Cert);
    }
}
