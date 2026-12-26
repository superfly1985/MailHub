//! 极简 HTTP/1.1 客户端，只服务在线备份这一件事（访问自己的备份服务器）。
//! 不引 HTTP 库：请求和响应都由两端自己控制，`Connection: close` 一问一答，
//! 读到对端关闭就是完整响应。TLS 复用收发邮件用的那套系统库连接代码。

use std::io::{Read, Write};
use std::time::Duration;

use crate::error::{Error, Result};
use crate::mail::tls::{self, Conn};

/// 连接建立的最长时间；读写超时复用 tls.rs 里的常量
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// 响应体的安全上限，防止对端异常时把内存吃光
const MAX_BODY: usize = 8 * 1024 * 1024;

#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// 非 2xx 一律报错。服务器（mailhub-backupd）的错误体是 {kind, message}，直接取 message
    pub fn error_for_status(self) -> Result<Response> {
        if (200..300).contains(&self.status) {
            return Ok(self);
        }
        let message = serde_json::from_slice::<serde_json::Value>(&self.body)
            .ok()
            .and_then(|v| v.get("message").and_then(|m| m.as_str()).map(str::to_string))
            .unwrap_or_else(|| format!("服务器返回 {status}", status = self.status));
        let err = match self.status {
            401 | 403 => Error::auth(message),
            422 => Error::config(message),
            413 | 507 => Error::general(message),
            _ => Error::network(format!("备份服务器返回 {status}：{message}", status = self.status)),
        };
        Err(err)
    }
}

struct Url {
    host: String,
    port: u16,
    path: String,
}

/// 只解析 scheme://host[:port]/path 形式，备份服务的地址都是自己配的，够用
fn parse_url(url: &str) -> Result<Url> {
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| Error::config(format!("备份服务地址不完整: {url}")))?;
    let (host_port, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if host_port.is_empty() {
        return Err(Error::config(format!("备份服务地址缺主机名: {url}")));
    }
    let (host, port) = match scheme {
        "https" => match host_port.rsplit_once(':') {
            Some((h, p)) => (h, p.parse().map_err(|_| Error::config(format!("端口不对: {url}")))?),
            None => (host_port, 443),
        },
        "http" => match host_port.rsplit_once(':') {
            Some((h, p)) => (h, p.parse().map_err(|_| Error::config(format!("端口不对: {url}")))?),
            None => (host_port, 80),
        },
        _ => return Err(Error::config("备份服务地址只支持 http/https")),
    };
    Ok(Url { host: host.to_string(), port, path: path.to_string() })
}

/// 发一个请求并读完整个响应。headers 里的值不能带换行（调用方都是自己拼的短字符串）
pub fn request(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
    read_timeout: Duration,
) -> Result<Response> {
    let u = parse_url(url)?;
    let stream = tls::connect_tcp(&u.host, u.port, CONNECT_TIMEOUT)?;
    stream.set_read_timeout(Some(read_timeout))?;
    let mut conn = if url.starts_with("https:") {
        Conn::Tls(tls::handshake(stream, &u.host, crate::model::TlsMode::Strict)?)
    } else {
        Conn::Plain(stream)
    };

    let host_header = if (u.port == 80 && url.starts_with("http:")) || (u.port == 443 && url.starts_with("https:")) {
        u.host.clone()
    } else {
        format!("{}:{}", u.host, u.port)
    };
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n",
        method = method.to_ascii_uppercase(),
        path = u.path,
        host = host_header
    );
    // 没写明长度时按无正文处理，Content-Length 必须有，否则服务器会等正文等到超时
    req.push_str(&format!("Content-Length: {}\r\n", body.map(|b| b.len()).unwrap_or(0)));
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    conn.write_all(req.as_bytes())?;
    if let Some(b) = body {
        conn.write_all(b)?;
    }
    conn.flush()?;

    let mut raw = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = conn.read(&mut buf)?;
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&buf[..n]);
        if raw.len() > MAX_BODY {
            return Err(Error::protocol("备份服务器响应超出大小上限"));
        }
    }

    let split = find_header_end(&raw).ok_or_else(|| Error::protocol("备份服务器响应不完整"))?;
    let head = String::from_utf8_lossy(&raw[..split.0]);
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or_default();
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| Error::protocol(format!("备份服务器响应状态不对: {status_line}")))?;
    let mut headers = Vec::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
    }
    let hv = |name: &str| headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
    let mut body_bytes = raw[split.1..].to_vec();
    if hv("transfer-encoding").map(|v| v.to_ascii_lowercase().contains("chunked")).unwrap_or(false) {
        body_bytes = decode_chunked(&body_bytes)?;
    } else if let Some(len) = hv("content-length").and_then(|v| v.parse::<usize>().ok()) {
        body_bytes.truncate(len);
    }
    Ok(Response { status, headers: headers.into_iter().map(|(k, v)| (k, v)).collect(), body: body_bytes })
}

/// 找到 \r\n\r\n 的位置，返回 (头部结束处, 正文开始处)
fn find_header_end(raw: &[u8]) -> Option<(usize, usize)> {
    raw.windows(4).position(|w| w == b"\r\n\r\n").map(|i| (i, i + 4))
}

/// 解开 chunked 编码（nginx 偶尔会对上游响应改用 chunked）
fn decode_chunked(data: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut rest = data;
    loop {
        let line_end = rest
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or_else(|| Error::protocol("chunked 响应不完整"))?;
        let size_str = String::from_utf8_lossy(&rest[..line_end]);
        let size_text = size_str.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_text, 16).map_err(|_| Error::protocol("chunked 长度不对"))?;
        rest = &rest[line_end + 2..];
        if size == 0 {
            break;
        }
        if rest.len() < size + 2 {
            return Err(Error::protocol("chunked 正文不完整"));
        }
        out.extend_from_slice(&rest[..size]);
        rest = &rest[size + 2..];
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    /// 起一个假服务器，把收到的请求原样回在响应里（GET）/或回预置响应
    fn echo_server(responses: Vec<(u16, Vec<(String, String)>, Vec<u8>)>) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen2 = seen.clone();
        std::thread::spawn(move || {
            let mut it = responses.into_iter();
            while let Ok((stream, _)) = listener.accept() {
                let Some((status, headers, body)) = it.next() else { break };
                let mut reader = BufReader::new(stream);
                let mut request_line = String::new();
                if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
                    break;
                }
                let mut content_length = 0usize;
                let mut header_lines: Vec<String> = Vec::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    let trimmed = line.trim_end();
                    if trimmed.is_empty() {
                        break;
                    }
                    header_lines.push(trimmed.to_string());
                    if let Some(v) = trimmed.to_ascii_lowercase().strip_prefix("content-length:") {
                        content_length = v.trim().parse().unwrap_or(0);
                    }
                }
                let mut body_bytes = vec![0u8; content_length];
                if content_length > 0 {
                    reader.read_exact(&mut body_bytes).unwrap();
                }
                seen2.lock().unwrap().push(format!(
                    "{}|{}|{}",
                    request_line.trim(),
                    header_lines.join(" ;; "),
                    String::from_utf8_lossy(&body_bytes)
                ));
                let mut out = format!("HTTP/1.1 {status} Test\r\nConnection: close\r\n");
                for (k, v) in &headers {
                    out.push_str(&format!("{k}: {v}\r\n"));
                }
                out.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
                let mut sock = reader.into_inner();
                let _ = sock.write_all(out.as_bytes());
                let _ = sock.write_all(&body);
            }
        });
        (format!("http://{addr}"), seen)
    }

    #[test]
    fn get_and_post_roundtrip() {
        let (base, seen) = echo_server(vec![
            (200, vec![("X-Test".into(), "yes".into())], b"hello".to_vec()),
            (422, vec![], serde_json::json!({"kind":"config","message":"密码不对"}).to_string().into_bytes()),
        ]);
        let resp = request("GET", &format!("{base}/v1/backup"), &[], None, Duration::from_secs(5)).unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.header("x-test"), Some("yes"));
        assert_eq!(resp.body, b"hello");

        let resp = request("POST", &format!("{base}/v1/register"), &[("Authorization", "Bearer a:b")], Some(br#"{"invite":""}"#), Duration::from_secs(5)).unwrap();
        assert_eq!(resp.status, 422);
        let err = resp.error_for_status().unwrap_err();
        assert_eq!(err.kind(), crate::error::ErrorKind::Config);
        assert!(err.to_string().contains("密码不对"));

        let seen = seen.lock().unwrap();
        assert!(seen[0].starts_with("GET /v1/backup HTTP/1.1"));
        assert!(seen[0].contains("Connection: close"));
        assert!(seen[1].starts_with("POST /v1/register HTTP/1.1"));
        assert!(seen[1].contains("Bearer a:b"));
        assert!(seen[1].ends_with("|{\"invite\":\"\"}"));
    }

    #[test]
    fn decodes_chunked_body() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut s = stream;
            let mut buf = vec![0u8; 1024];
            let _ = s.read(&mut buf);
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n5\r\nhello\r\n3;ext=1\r\nabc\r\n0\r\n\r\n");
        });
        let resp = request("GET", &format!("http://{addr}/x"), &[], None, Duration::from_secs(5)).unwrap();
        assert_eq!(resp.body, b"helloabc");
    }

    #[test]
    fn url_parse_rejects_garbage() {
        assert!(request("GET", "notaurl", &[], None, Duration::from_secs(1)).is_err());
        assert!(request("GET", "ftp://x/", &[], None, Duration::from_secs(1)).is_err());
        assert!(request("GET", "http://", &[], None, Duration::from_secs(1)).is_err());
    }
}
