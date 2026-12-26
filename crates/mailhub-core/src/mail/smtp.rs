//! 极简 SMTP 客户端：EHLO →（STARTTLS）→ AUTH → MAIL / RCPT / DATA。
//! 覆盖 163、QQ、Foxmail、新浪等国内邮箱的 465（SSL）和 587（STARTTLS）两种接法。

use std::io::{self, Read, Write};
use std::net::TcpStream;

use base64::Engine as _;
use native_tls::TlsStream;

use super::tls::{self, COMMAND_TIMEOUT, CONNECT_TIMEOUT, WRITE_TIMEOUT};
use crate::error::{Error, Result};
use crate::model::{Account, Security, TlsMode};

/// 带行缓冲的读写包装（TLS 流不支持 Seek，用不了 BufReader 的 Write）
struct LineIo<S> {
    inner: S,
    buf: Vec<u8>,
    pos: usize,
}

impl<S: Read> LineIo<S> {
    fn new(inner: S) -> Self {
        Self {
            inner,
            buf: Vec::new(),
            pos: 0,
        }
    }

    /// 追加读到 `out`，返回本次追加的字节数；0 表示对端关闭
    fn read_line(&mut self, out: &mut String) -> io::Result<usize> {
        loop {
            if let Some(nl) = self.buf[self.pos..].iter().position(|&b| b == b'\n') {
                let end = self.pos + nl + 1;
                let line = String::from_utf8_lossy(&self.buf[self.pos..end]).into_owned();
                self.pos = end;
                if self.pos == self.buf.len() {
                    self.buf.clear();
                    self.pos = 0;
                }
                out.push_str(&line);
                return Ok(line.len());
            }
            if self.pos > 0 {
                self.buf.drain(..self.pos);
                self.pos = 0;
            }
            let mut chunk = [0u8; 4096];
            let n = self.inner.read(&mut chunk)?;
            if n == 0 {
                return Ok(0);
            }
            self.buf.extend_from_slice(&chunk[..n]);
        }
    }
}

enum Sock {
    Plain(LineIo<TcpStream>),
    Tls(LineIo<TlsStream<TcpStream>>),
}

impl Sock {
    fn read_line(&mut self, buf: &mut String) -> io::Result<usize> {
        match self {
            Sock::Plain(s) => s.read_line(buf),
            Sock::Tls(s) => s.read_line(buf),
        }
    }
    fn write_all(&mut self, b: &[u8]) -> io::Result<()> {
        match self {
            Sock::Plain(s) => s.inner.write_all(b),
            Sock::Tls(s) => s.inner.write_all(b),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Sock::Plain(s) => s.inner.flush(),
            Sock::Tls(s) => s.inner.flush(),
        }
    }
}

#[derive(Debug, Clone)]
struct Reply {
    code: u16,
    lines: Vec<String>,
}

/// 扩展后面可能带参数（`SIZE 52428800`），只比对名字
fn has_ext(list: &[String], name: &str) -> bool {
    list.iter().any(|e| e == name || e.starts_with(&format!("{name} ")))
}

impl Reply {
    fn text(&self) -> String {
        self.lines
            .iter()
            .map(|l| l.get(4..).unwrap_or(l).to_string())
            .collect::<Vec<_>>()
            .join(" / ")
    }
}

pub struct SmtpClient {
    sock: Sock,
    extensions: Vec<String>,
}

fn read_reply(sock: &mut Sock) -> Result<Reply> {
    let mut lines = Vec::new();
    loop {
        let mut line = String::new();
        let n = sock
            .read_line(&mut line)
            .map_err(|e| Error::network(format!("读取 SMTP 响应失败: {e}")))?;
        if n == 0 {
            return Err(Error::network("SMTP 连接已断开"));
        }
        let line = line.trim_end_matches(['\r', '\n']).to_string();
        if line.len() < 3 {
            return Err(Error::protocol(format!("SMTP 响应无法识别: {line}")));
        }
        let code: u16 = line[..3]
            .parse()
            .map_err(|_| Error::protocol(format!("SMTP 响应无法识别: {line}")))?;
        let more = line.as_bytes().get(3) == Some(&b'-');
        lines.push(line);
        if !more {
            return Ok(Reply { code, lines });
        }
        if lines.len() > 50 {
            return Err(Error::protocol("SMTP 响应过长"));
        }
    }
}

fn smtp_error(reply: &Reply) -> Error {
    let text = reply.text();
    match reply.code {
        535 | 534 | 530 | 531 => Error::auth(format!("授权码被拒绝（{} {}）", reply.code, text)),
        421 | 450 | 451 | 452 => Error::RateLimited(format!("服务器暂时拒绝（{} {}）", reply.code, text)),
        550 | 551 | 553 => Error::protocol(format!("收件人被拒绝（{} {}）", reply.code, text)),
        552 => Error::protocol(format!("邮件太大（{} {}）", reply.code, text)),
        554 => Error::protocol(format!("服务器拒绝接收（554 {}）", text)),
        _ => Error::protocol(format!("SMTP 返回 {} {}", reply.code, text)),
    }
}

impl SmtpClient {
    pub fn connect(host: &str, port: u16, security: Security, tls_mode: TlsMode) -> Result<Self> {
        let tcp = tls::connect_tcp(host, port, CONNECT_TIMEOUT)?;
        // 465 端口一连上就是 TLS，问候也要在握手之后读
        let mut sock = match security {
            Security::Ssl => Sock::Tls(LineIo::new(tls::handshake(tcp, host, tls_mode)?)),
            Security::None | Security::StartTls => Sock::Plain(LineIo::new(tcp)),
        };
        let greeting = read_reply(&mut sock)?;
        if greeting.code != 220 {
            return Err(smtp_error(&greeting));
        }
        let mut c = SmtpClient {
            sock,
            extensions: Vec::new(),
        };
        c.ehlo()?;
        if security == Security::StartTls {
            c.expect("STARTTLS", &[220])?;
            let Sock::Plain(io) = c.sock else {
                return Err(Error::protocol("内部错误：STARTTLS 前不是明文连接"));
            };
            let tcp = io.inner;
            tcp.set_read_timeout(Some(COMMAND_TIMEOUT))?;
            tcp.set_write_timeout(Some(WRITE_TIMEOUT))?;
            let stream = tls::handshake(tcp, host, tls_mode)?;
            c.sock = Sock::Tls(LineIo::new(stream));
            c.ehlo()?;
        }
        Ok(c)
    }

    fn ehlo(&mut self) -> Result<()> {
        let reply = self.command("EHLO MailHub")?;
        if reply.code != 250 {
            // 老服务器不认 EHLO，退回 HELO
            let r = self.command("HELO MailHub")?;
            if r.code != 250 {
                return Err(smtp_error(&r));
            }
            self.extensions.clear();
            return Ok(());
        }
        self.extensions = reply
            .lines
            .iter()
            .filter_map(|l| l.get(4..).map(|s| s.trim().to_ascii_lowercase()))
            .collect();
        Ok(())
    }

    fn has(&self, name: &str) -> bool {
        has_ext(&self.extensions, name)
    }

    /// 服务器公告的扩展（小写，含参数），排查连接问题时看
    pub fn extensions(&self) -> &[String] {
        &self.extensions
    }

    fn command(&mut self, line: &str) -> Result<Reply> {
        let mut buf = String::with_capacity(line.len() + 2);
        buf.push_str(line);
        buf.push_str("\r\n");
        self.sock
            .write_all(buf.as_bytes())
            .map_err(|e| Error::network(format!("发送 SMTP 命令失败: {e}")))?;
        self.sock
            .flush()
            .map_err(|e| Error::network(format!("发送 SMTP 命令失败: {e}")))?;
        read_reply(&mut self.sock)
    }

    fn expect(&mut self, line: &str, codes: &[u16]) -> Result<Reply> {
        let reply = self.command(line)?;
        if codes.contains(&reply.code) {
            Ok(reply)
        } else {
            Err(smtp_error(&reply))
        }
    }

    pub fn login(&mut self, user: &str, password: &str) -> Result<()> {
        let auths: Vec<String> = self
            .extensions
            .iter()
            .filter(|e| e.starts_with("auth "))
            .flat_map(|e| e[5..].split_whitespace().map(|s| s.to_string()))
            .collect();
        let b64 = |s: &str| base64::engine::general_purpose::STANDARD.encode(s);
        if auths.iter().any(|a| a == "plain") {
            self.expect(
                &format!("AUTH PLAIN {}", b64(&format!("\0{user}\0{password}"))),
                &[235],
            )?;
        } else if auths.iter().any(|a| a == "login") {
            self.expect("AUTH LOGIN", &[334])?;
            self.expect(&b64(user), &[334])?;
            self.expect(&b64(password), &[235])?;
        } else {
            return Err(Error::auth("服务器没有提供 AUTH PLAIN / AUTH LOGIN"));
        }
        Ok(())
    }

    /// 投递一封邮件，返回服务器最后一句回复（通常含队列编号）
    pub fn send(&mut self, from: &str, to: &[String], data: &[u8]) -> Result<String> {
        let mut mail = format!("MAIL FROM:<{from}>");
        if self.has("size") {
            mail.push_str(&format!(" SIZE={}", data.len()));
        }
        self.expect(&mail, &[250])?;
        for r in to {
            self.expect(&format!("RCPT TO:<{r}>"), &[250, 251])?;
        }
        self.expect("DATA", &[354])?;
        let body = stuff_dots(data);
        self.sock
            .write_all(&body)
            .and_then(|_| self.sock.write_all(b"\r\n.\r\n"))
            .and_then(|_| self.sock.flush())
            .map_err(|e| Error::network(format!("发送邮件内容失败: {e}")))?;
        let reply = read_reply(&mut self.sock)?;
        if reply.code != 250 {
            return Err(smtp_error(&reply));
        }
        Ok(reply.text())
    }

    pub fn quit(mut self) {
        let _ = self.command("QUIT");
    }
}

/// SMTP 的点填充：行首的点要写成两个点；统一成 CRLF 换行
fn stuff_dots(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 16);
    let mut at_line_start = true;
    let mut i = 0;
    while i < data.len() {
        let b = data[i];
        if b == b'\r' && data.get(i + 1) == Some(&b'\n') {
            out.extend_from_slice(b"\r\n");
            at_line_start = true;
            i += 2;
            continue;
        }
        if b == b'\n' {
            out.extend_from_slice(b"\r\n");
            at_line_start = true;
            i += 1;
            continue;
        }
        if at_line_start && b == b'.' {
            out.push(b'.');
        }
        out.push(b);
        at_line_start = false;
        i += 1;
    }
    if !at_line_start {
        out.extend_from_slice(b"\r\n");
    }
    out
}

/// 用账号配置发送一封邮件。`envelope_to` 是所有实际收件人（含密送）
pub fn send_mail(
    account: &Account,
    password: &str,
    raw: &[u8],
    envelope_to: &[String],
) -> Result<String> {
    let mut c = SmtpClient::connect(
        &account.smtp.host,
        account.smtp.port,
        account.smtp.security,
        account.tls_mode,
    )?;
    c.login(account.smtp_user(), password)?;
    let result = c.send(&account.email, envelope_to, raw);
    c.quit();
    result
}

/// 设置页"测试连接"用：连上并登录
pub fn test_connection(account: &Account, password: &str) -> Result<()> {
    let mut c = SmtpClient::connect(
        &account.smtp.host,
        account.smtp.port,
        account.smtp.security,
        account.tls_mode,
    )?;
    c.login(account.smtp_user(), password)?;
    c.quit();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dot_stuffing() {
        assert_eq!(stuff_dots(b"hello\r\n.world\r\n"), b"hello\r\n..world\r\n");
        assert_eq!(stuff_dots(b"a\n..b\n"), b"a\r\n...b\r\n");
        assert_eq!(stuff_dots(b".\r\n"), b"..\r\n");
        assert_eq!(stuff_dots(b"plain"), b"plain\r\n");
        assert_eq!(stuff_dots(b"x.y\r\nz"), b"x.y\r\nz\r\n");
    }

    #[test]
    fn reply_error_classes() {
        let r = |code: u16, text: &str| Reply {
            code,
            lines: vec![format!("{code} {text}")],
        };
        assert_eq!(r(535, "auth failed").code, 535);
        assert!(matches!(smtp_error(&r(535, "x")), Error::Auth(_)));
        assert!(matches!(smtp_error(&r(451, "busy")), Error::RateLimited(_)));
        assert!(matches!(smtp_error(&r(554, "spam")), Error::Protocol(_)));
    }

    #[test]
    fn extension_with_argument_is_matched() {
        let ext: Vec<String> = ["size 52428800", "8bitmime", "auth login plain", "starttls"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert!(has_ext(&ext, "size"));
        assert!(has_ext(&ext, "starttls"));
        assert!(!has_ext(&ext, "smtputf8"));
    }

    #[test]
    fn line_io_reads_lines_across_chunks() {
        let mut data = b"250-a\r\n250 b\r\n".as_slice();
        let mut io = LineIo::new(&mut data);
        let mut out = String::new();
        io.read_line(&mut out).unwrap();
        io.read_line(&mut out).unwrap();
        assert_eq!(out, "250-a\r\n250 b\r\n");
        let mut again = String::new();
        assert_eq!(io.read_line(&mut again).unwrap(), 0);
    }
}
