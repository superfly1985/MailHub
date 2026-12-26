//! 邮件解析：原始字节（RFC822）→ 头部字段、正文、附件。
//! 正文 HTML 在这里做净化和 `cid:` 图片改写，前端只负责展示。

use mail_parser::{AddressList, Message, TextList};
use serde_json::{Map, Value};

use crate::address::Addr;
use crate::db::{NewAttachment, NewMessage};
use crate::error::{Error, Result};
use crate::text;

#[derive(Debug, Clone, Default)]
pub struct HeaderFields {
    pub subject: String,
    pub from: Addr,
    pub to: Vec<Addr>,
    pub cc: Vec<Addr>,
    pub bcc: Vec<Addr>,
    pub reply_to: Vec<Addr>,
    /// 秒级时间戳；邮件头没有日期时为 0，由调用方用服务器时间补
    pub date: i64,
    pub message_id: Option<String>,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct AttachmentData {
    pub filename: String,
    pub content_type: String,
    pub size: usize,
    pub content_id: Option<String>,
    pub inline: bool,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Default)]
pub struct ParsedMail {
    pub header: HeaderFields,
    pub body_text: String,
    /// 原始 HTML（未净化）
    pub body_html: String,
    pub attachments: Vec<AttachmentData>,
    /// 头部原样，键小写；重复的头是数组
    pub headers_json: Value,
}

fn addresses(list: Option<AddressList<'_>>) -> Vec<Addr> {
    list.map(|l| {
        l.mailboxes()
            .map(|mb| Addr::new(mb.name().unwrap_or(""), mb.address().unwrap_or("")))
            .filter(|a| !a.email.is_empty())
            .collect()
    })
    .unwrap_or_default()
}

fn text_list(l: Option<TextList<'_>>) -> Vec<String> {
    l.map(|t| {
        t.iter()
            .flat_map(|s| s.split_whitespace())
            .map(|s| s.trim_matches(['<', '>']).to_string())
            .filter(|s| !s.is_empty())
            .collect()
    })
    .unwrap_or_default()
}

fn headers_from(message: &Message<'_>) -> HeaderFields {
    let mut from = addresses(message.from());
    if from.is_empty() {
        from = addresses(message.sender());
    }
    let from = from.into_iter().next().unwrap_or_default();
    let in_reply_to = message
        .in_reply_to()
        .and_then(|t| t.iter().next().map(|s| s.trim().trim_matches(['<', '>']).to_string()))
        .filter(|s| !s.is_empty());
    HeaderFields {
        subject: message.subject().unwrap_or("").trim().to_string(),
        from,
        to: addresses(message.to()),
        cc: addresses(message.cc()),
        bcc: addresses(message.bcc()),
        reply_to: addresses(message.reply_to()),
        date: message.date().map(|d| d.to_timestamp()).unwrap_or(0),
        message_id: message
            .message_id()
            .map(|s| s.trim().trim_matches(['<', '>']).to_string())
            .filter(|s| !s.is_empty()),
        in_reply_to,
        references: text_list(message.references()),
    }
}

/// 解析 `BODY[HEADER.FIELDS (...)]` 返回的头部块
pub fn parse_header_block(raw: &[u8]) -> HeaderFields {
    let parser = mail_parser::MessageParser::new();
    if let Some(m) = parser.parse_headers(raw) {
        return headers_from(&m);
    }
    let mut buf = Vec::with_capacity(raw.len() + 4);
    buf.extend_from_slice(raw);
    buf.extend_from_slice(b"\r\n\r\n");
    if let Some(m) = parser.parse(&buf) {
        return headers_from(&m);
    }
    fallback_headers(raw)
}

/// 极端情况：头部块本身就不合法，手工找 Subject / From / Date
fn fallback_headers(raw: &[u8]) -> HeaderFields {
    let text = String::from_utf8_lossy(raw);
    let mut h = HeaderFields::default();
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("subject:") {
            h.subject = line[8..].trim().to_string();
        } else if lower.starts_with("from:") {
            h.from = Addr::parse_one(line[5..].trim()).unwrap_or_default();
        } else if lower.starts_with("date:") {
            h.date = chrono::DateTime::parse_from_rfc2822(line[5..].trim())
                .map(|d| d.timestamp())
                .unwrap_or(0);
        } else if lower.starts_with("message-id:") {
            h.message_id = Some(line[11..].trim().trim_matches(['<', '>']).to_string());
        }
    }
    h
}

/// 解析整封邮件
pub fn parse_full(raw: &[u8]) -> Result<ParsedMail> {
    let message = mail_parser::MessageParser::new()
        .parse(raw)
        .ok_or_else(|| Error::protocol("邮件内容无法解析"))?;
    let header = headers_from(&message);
    let body_html = message
        .body_html(0)
        .map(|c| c.into_owned())
        .unwrap_or_default();
    let body_text = match message.body_text(0) {
        Some(t) if !t.trim().is_empty() => t.trim_end().to_string(),
        _ if !body_html.is_empty() => text::html_to_text(&body_html),
        _ => String::new(),
    };

    // 附件 = 不在正文里的叶子部件（含正文引用的内嵌图片，阅读时要靠它们显示 cid: 图片）
    let mut attachments = Vec::new();
    for part in message.parts() {
        if part.is_multipart() {
            continue;
        }
        // 正文里的文本部件不算附件；正文引用的内嵌图片要留着，阅读时靠它显示 cid: 图片
        let is_body_text = (part.in_text_body() || part.in_html_body())
            && part.is_text()
            && part.attachment_name().is_none();
        if is_body_text {
            continue;
        }
        if part.message().id() != 0 {
            // 转发邮件（message/rfc822）内部的东西跟着整封走，不单独列
            continue;
        }
        let data = if part.is_message() {
            part.raw().to_vec()
        } else {
            part.decoded().into_owned()
        };
        if data.is_empty() && part.attachment_name().is_none() && part.content_id().is_none() {
            continue;
        }
        let content_type = part
            .content_type()
            .map(|c| match c.subtype() {
                Some(sub) => format!("{}/{}", c.ctype(), sub),
                None => c.ctype().to_string(),
            })
            .unwrap_or_else(|| "application/octet-stream".into())
            .to_ascii_lowercase();
        let filename = part
            .attachment_name()
            .map(|s| s.to_string())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| default_attachment_name(&content_type, attachments.len()));
        attachments.push(AttachmentData {
            filename,
            content_type,
            size: data.len(),
            content_id: part
                .content_id()
                .map(|s| s.trim().trim_matches(['<', '>']).to_string())
                .filter(|s| !s.is_empty()),
            inline: part.is_inline() || part.content_id().is_some(),
            data,
        });
    }

    let mut headers = Map::new();
    for h in message.headers() {
        let value = String::from_utf8_lossy(h.raw_value()).trim().to_string();
        let key = h.name().as_str().to_ascii_lowercase();
        match headers.get_mut(&key) {
            Some(Value::Array(a)) => a.push(Value::String(value)),
            Some(v) => {
                let prev = v.take();
                headers.insert(key, Value::Array(vec![prev, Value::String(value)]));
            }
            None => {
                headers.insert(key, Value::String(value));
            }
        }
    }

    Ok(ParsedMail {
        header,
        body_text,
        body_html,
        attachments,
        headers_json: Value::Object(headers),
    })
}

fn default_attachment_name(content_type: &str, idx: usize) -> String {
    let ext = content_type
        .rsplit('/')
        .next()
        .filter(|s| (1..=5).contains(&s.len()) && s.chars().all(|c| c.is_ascii_alphanumeric()))
        .unwrap_or("bin");
    format!("attachment{}.{ext}", idx + 1)
}

/// 展示用的 HTML：净化 + 把 `cid:` 内嵌图片指向应用自己的资源地址
pub fn prepare_html(html: &str, message_id: i64) -> String {
    let clean = text::sanitize_html(html);
    text::rewrite_cid(&clean, &format!("http://mailhub.localhost/cid/{message_id}"))
}

/// 把 IMAP 取回的某个 MIME 部件按它自己的编码/字符集解码成文本
pub fn decode_part(part_type: &str, charset: Option<&str>, encoding: &str, raw: &[u8]) -> String {
    let mut head = format!("Content-Type: {part_type}");
    if let Some(cs) = charset {
        head.push_str(&format!("; charset=\"{cs}\""));
    }
    head.push_str("\r\nContent-Transfer-Encoding: ");
    head.push_str(if encoding.is_empty() { "7bit" } else { encoding });
    head.push_str("\r\n\r\n");
    let mut bytes = head.into_bytes();
    bytes.extend_from_slice(raw);
    mail_parser::MessageParser::new()
        .parse(&bytes)
        .and_then(|m| m.body_text(0).map(|c| c.into_owned()))
        .unwrap_or_else(|| String::from_utf8_lossy(raw).into_owned())
}

/// 由头部 + 服务器元数据生成可入库的结构（正文还没下载的版本）
#[allow(clippy::too_many_arguments)]
pub fn new_message_from_headers(
    account_id: &str,
    folder_id: i64,
    uid: u32,
    flags: &[String],
    internal_date: i64,
    size: u32,
    header: &HeaderFields,
    attachments: Vec<NewAttachment>,
) -> NewMessage {
    let has = |name: &str| crate::mail::imap::has_flag(flags, name);
    let attachment_count = attachments.len() as i32;
    NewMessage {
        account_id: account_id.to_string(),
        folder_id,
        uid: Some(uid),
        message_id: header.message_id.clone(),
        in_reply_to: header.in_reply_to.clone(),
        references: header.references.clone(),
        subject: header.subject.clone(),
        from: header.from.clone(),
        to: header.to.clone(),
        cc: header.cc.clone(),
        bcc: header.bcc.clone(),
        reply_to: header.reply_to.clone(),
        date: if header.date > 0 {
            header.date
        } else {
            internal_date
        },
        internal_date,
        size: size as i64,
        unread: !has("\\Seen"),
        starred: has("\\Flagged"),
        draft: has("\\Draft"),
        answered: has("\\Answered"),
        forwarded: flags.iter().any(|f| f.to_ascii_lowercase().contains("forwarded")),
        has_attachments: attachment_count > 0,
        attachment_count,
        snippet: text::snippet(&header.subject, 160),
        attachments,
        ..Default::default()
    }
}

/// 没有 BODYSTRUCTURE 时，从头部粗略判断有没有附件
pub fn header_suggests_attachments(raw: &[u8]) -> bool {
    let lower = String::from_utf8_lossy(raw).to_ascii_lowercase();
    lower.contains("content-type: multipart/mixed")
        || lower.contains("content-disposition: attachment")
        || lower.contains("filename=")
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

    fn b64(s: &str) -> String {
        base64::engine::general_purpose::STANDARD.encode(s)
    }

    fn sample() -> Vec<u8> {
        format!(
            "From: =?UTF-8?B?{}?= <zhangsan@example.com>\r\n\
             To: me@163.com\r\n\
             Subject: =?UTF-8?B?{}?=\r\n\
             Date: Sat, 26 Dec 2026 10:00:00 +0800\r\n\
             Message-ID: <abc123@example.com>\r\n\
             MIME-Version: 1.0\r\n\
             Content-Type: multipart/alternative; boundary=\"b1\"\r\n\
             \r\n\
             --b1\r\n\
             Content-Type: text/plain; charset=utf-8\r\n\
             Content-Transfer-Encoding: base64\r\n\
             \r\n\
             {}\r\n\
             --b1\r\n\
             Content-Type: text/html; charset=utf-8\r\n\
             Content-Transfer-Encoding: base64\r\n\
             \r\n\
             {}\r\n\
             --b1--\r\n",
            b64("张三"),
            b64("项目周报"),
            b64("项目周报"),
            b64("<html><body><p>项目周报<script>alert(1)</script></p></body></html>")
        )
        .into_bytes()
    }

    #[test]
    fn parses_headers_only() {
        let raw = sample();
        let end = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let h = parse_header_block(&raw[..end]);
        assert_eq!(h.subject, "项目周报");
        assert_eq!(h.from.name, "张三");
        assert_eq!(h.from.email, "zhangsan@example.com");
        let expected = chrono::DateTime::parse_from_rfc2822("Sat, 26 Dec 2026 10:00:00 +0800")
            .unwrap()
            .timestamp();
        assert_eq!(h.date, expected);
        assert_eq!(h.message_id.as_deref(), Some("abc123@example.com"));
    }

    #[test]
    fn fallback_handles_broken_headers() {
        let h = fallback_headers(b"Subject: plain\r\nFrom: Li Na <li@x.cn>\r\n");
        assert_eq!(h.subject, "plain");
        assert_eq!(h.from.email, "li@x.cn");
    }

    #[test]
    fn parses_full_and_prepares_html() {
        let m = parse_full(&sample()).unwrap();
        assert_eq!(m.body_text, "项目周报");
        assert!(m.body_html.contains("<p>项目周报"));
        let html = prepare_html(&m.body_html, 7);
        assert!(!html.contains("script"));
        assert!(html.contains("<p>项目周报"));
        assert!(m.headers_json["content-type"].is_string());
    }

    #[test]
    fn decodes_part_bytes() {
        let raw = b64("项目周");
        assert_eq!(decode_part("text/plain", Some("utf-8"), "base64", raw.as_bytes()), "项目周");
        let qp = "=E9=A1=B9=E7=9B=AE".as_bytes();
        assert_eq!(decode_part("text/plain", Some("utf-8"), "quoted-printable", qp), "项目");
    }

    #[test]
    fn new_message_from_header_flags() {
        let raw = sample();
        let end = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let h = parse_header_block(&raw[..end]);
        let flags = vec!["\\Seen".to_string(), "\\Flagged".to_string()];
        let m = new_message_from_headers("a1", 3, 9, &flags, 1_800_000_000, 1234, &h, vec![]);
        assert!(!m.unread);
        assert!(m.starred);
        assert_eq!(m.uid, Some(9));
        assert_eq!(m.size, 1234);
        assert!(!m.has_attachments);
    }
}
