//! 用 mail-builder 把写信表单拼成一封标准的 MIME 邮件。

use std::path::Path;

use mail_builder::headers::address::Address;
use mail_builder::headers::content_type::ContentType;
use mail_builder::headers::message_id::MessageId;
use mail_builder::MessageBuilder;

use crate::address::Addr;
use crate::error::Result;
use crate::text;

/// 写信时要带上的一个文件
#[derive(Debug, Clone)]
pub struct OutgoingAttachment {
    pub filename: String,
    pub content_type: String,
    pub data: Vec<u8>,
    /// 内嵌图片的 content-id（有值时作为 inline 部分，正文用 cid: 引用）
    pub cid: Option<String>,
}

pub struct Outgoing<'a> {
    pub from: &'a Addr,
    pub to: &'a [Addr],
    pub cc: &'a [Addr],
    pub bcc: &'a [Addr],
    pub reply_to: &'a [Addr],
    pub subject: &'a str,
    /// 至少给一个；两个都有时是 alternative
    pub html: &'a str,
    pub text: &'a str,
    pub attachments: &'a [OutgoingAttachment],
    /// 不带尖括号
    pub message_id: &'a str,
    pub in_reply_to: Option<&'a str>,
    pub references: &'a [String],
}

/// 没有名字就不写显示名（写成 `"" <a@b>` 不好看，有的客户端还会显示一对引号）
fn mailbox(a: &Addr) -> Address<'static> {
    let name = a.name.trim();
    Address::new_address((!name.is_empty()).then(|| name.to_string()), a.email.clone())
}

fn addr_list(list: &[Addr]) -> Option<Address<'static>> {
    if list.is_empty() {
        return None;
    }
    Some(Address::new_list(list.iter().map(mailbox).collect()))
}

fn ids(list: &[String]) -> Option<MessageId<'static>> {
    if list.is_empty() {
        return None;
    }
    Some(MessageId::new_list(list.iter().map(|s| s.to_string())))
}

pub fn build(m: &Outgoing<'_>) -> Result<Vec<u8>> {
    let mut b = MessageBuilder::new()
        .from(mailbox(&m.from))
        .subject(m.subject)
        .message_id(MessageId::new(m.message_id))
        .header("X-Mailer", mail_builder::headers::text::Text::new("MailHub"))
        .header("MIME-Version", mail_builder::headers::text::Text::new("1.0"));
    if let Some(a) = addr_list(m.to) {
        b = b.to(a);
    }
    if let Some(a) = addr_list(m.cc) {
        b = b.cc(a);
    }
    // 密送人不写进头部，只走 SMTP 信封
    if let Some(a) = addr_list(m.reply_to) {
        b = b.reply_to(a);
    }
    if let Some(id) = m.in_reply_to {
        b = b.in_reply_to(MessageId::new(id));
    }
    if let Some(r) = ids(m.references) {
        b = b.references(r);
    }
    let html = m.html.trim();
    let text = if m.text.trim().is_empty() {
        text::html_to_text(html)
    } else {
        m.text.to_string()
    };
    if !text.is_empty() {
        b = b.text_body(text);
    } else if html.is_empty() {
        // 只有附件的邮件也保留一个空的纯文本正文，避免部分客户端把没有正文的 multipart 当成异常
        b = b.text_body(String::new());
    }
    if !html.is_empty() {
        b = b.html_body(html.to_string());
    }
    for att in m.attachments {
        let ctype = ContentType::new(att.content_type.as_str());
        let data = att.data.clone();
        match &att.cid {
            Some(cid) => b = b.inline(ctype, cid.as_str(), data),
            None => b = b.attachment(ctype, att.filename.as_str(), data),
        }
    }
    Ok(b.write_to_vec()?)
}

/// 读文件并猜类型
pub fn attachment_from_file(path: &Path) -> Result<OutgoingAttachment> {
    let data = std::fs::read(path)?;
    let filename = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "attachment".into());
    let content_type = guess_content_type(&filename);
    Ok(OutgoingAttachment {
        filename,
        content_type,
        data,
        cid: None,
    })
}

pub fn guess_content_type(filename: &str) -> String {
    let ext = filename
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let t = match ext.as_str() {
        "pdf" => "application/pdf",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "txt" | "log" | "md" => "text/plain",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "json" => "application/json",
        "xml" => "application/xml",
        "zip" => "application/zip",
        "rar" => "application/vnd.rar",
        "7z" => "application/x-7z-compressed",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        "eml" => "message/rfc822",
        _ => "application/octet-stream",
    };
    t.to_string()
}

/// 生成一个新的 Message-ID（不带尖括号）
pub fn new_message_id(domain: &str) -> String {
    let id = uuid::Uuid::new_v4().simple().to_string();
    let host = if domain.is_empty() { "mailhub.local" } else { domain };
    format!("{}@{host}", &id[..24])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_multipart_with_attachment() {
        let me = Addr::new("付立业", "me@163.com");
        let to = vec![Addr::new("张三", "zs@qq.com")];
        let cc = vec![Addr::email_only("li@sina.com")];
        let atts = vec![OutgoingAttachment {
            filename: "报价单.pdf".into(),
            content_type: "application/pdf".into(),
            data: vec![1, 2, 3],
            cid: None,
        }];
        let refs = vec!["old@x".to_string()];
        let raw = build(&Outgoing {
            from: &me,
            to: &to,
            cc: &cc,
            bcc: &[],
            reply_to: &[],
            subject: "关于报价",
            html: "<p>请查收<b>附件</b></p>",
            text: "",
            attachments: &atts,
            message_id: "new1@163.com",
            in_reply_to: Some("old@x"),
            references: &refs,
        })
        .unwrap();
        let parsed = crate::mail::mime::parse_full(&raw).unwrap();
        assert_eq!(parsed.header.subject, "关于报价");
        assert_eq!(parsed.header.from.email, "me@163.com");
        assert_eq!(parsed.header.to[0].email, "zs@qq.com");
        assert_eq!(parsed.header.cc[0].email, "li@sina.com");
        assert_eq!(parsed.header.in_reply_to.as_deref(), Some("old@x"));
        assert!(parsed.body_html.contains("<b>附件</b>"));
        assert_eq!(parsed.body_text, "请查收附件");
        assert_eq!(parsed.attachments.len(), 1);
        assert_eq!(parsed.attachments[0].filename, "报价单.pdf");
        assert_eq!(parsed.attachments[0].data, vec![1, 2, 3]);
    }

    #[test]
    fn attachment_only_mail_keeps_empty_text_part() {
        let me = Addr::email_only("a@163.com");
        let to = vec![Addr::email_only("b@163.com")];
        let atts = vec![OutgoingAttachment {
            filename: "方案.pdf".into(),
            content_type: "application/pdf".into(),
            data: vec![4, 5, 6],
            cid: None,
        }];
        let raw = build(&Outgoing {
            from: &me,
            to: &to,
            cc: &[],
            bcc: &[],
            reply_to: &[],
            subject: "",
            html: "",
            text: "",
            attachments: &atts,
            message_id: "m3@163.com",
            in_reply_to: None,
            references: &[],
        })
        .unwrap();
        let parsed = crate::mail::mime::parse_full(&raw).unwrap();
        assert!(parsed.body_text.is_empty());
        assert_eq!(parsed.attachments.len(), 1);
        assert_eq!(parsed.attachments[0].filename, "方案.pdf");
        assert_eq!(parsed.attachments[0].data, vec![4, 5, 6]);
    }

    #[test]
    fn inline_images_and_bcc() {
        let me = Addr::email_only("a@163.com");
        let to = vec![Addr::email_only("b@163.com")];
        let atts = vec![OutgoingAttachment {
            filename: "pic.png".into(),
            content_type: "image/png".into(),
            data: vec![9],
            cid: Some("img1".into()),
        }];
        let raw = build(&Outgoing {
            from: &me,
            to: &to,
            cc: &[],
            bcc: &[],
            reply_to: &[],
            subject: "图",
            html: "<img src=\"cid:img1\">",
            text: "",
            attachments: &atts,
            message_id: "m2@163.com",
            in_reply_to: None,
            references: &[],
        })
        .unwrap();
        let parsed = crate::mail::mime::parse_full(&raw).unwrap();
        assert_eq!(parsed.attachments.len(), 1);
        assert_eq!(parsed.attachments[0].content_id.as_deref(), Some("img1"));
        assert!(parsed.attachments[0].inline);
    }
}
