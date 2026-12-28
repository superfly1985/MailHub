//! 造一批看起来像真的的邮件：中文发件人、附件、HTML 正文，日期铺在过去一年里。

use chrono::{DateTime, Duration, Local};
use crate::support::Mail;

const SENDERS: [(&str, &str); 8] = [
    ("财务部", "finance@example.com"),
    ("张伟", "zhangwei@example.cn"),
    ("Alice Chen", "alice@example.org"),
    ("李娜", "lina@example.com"),
    ("王强", "wangqiang@example.cn"),
    ("运维监控", "alert@ops.example.net"),
    ("产品团队", "team@example.cn"),
    ("Bob Smith", "bob@example.org"),
];

const SUBJECTS: [&str; 12] = [
    "12月报销发票",
    "项目周报",
    "关于下周会议安排",
    "发票信息确认",
    "Re: 合同评审意见",
    "系统告警：磁盘使用率 85%",
    "年终聚餐报名",
    "Quarterly report",
    "发票已开具",
    "账号安全提醒",
    "文档更新通知",
    "请假申请",
];

const BODIES: [&str; 5] = [
    "你好，\n\n附件是这个月的报销发票，麻烦核对后回复。\n\n谢谢！",
    "各位好，\n\n本周进展：登录模块已完成，附件上传在联调中，预计周四提测。\n风险：163 的 IMAP 连接偶尔被限流，已加退避。\n\n下周计划见文档。",
    "Hi team,\n\nThe quarterly numbers are attached. Revenue is up 12% quarter over quarter,\nmostly driven by the enterprise tier. Let's discuss in Thursday's sync.\n\nBest,\nAlice",
    "系统检测到 /dev/sda1 使用率达到 85%，请尽快清理日志或扩容。\n主机：web-03\n时间：今天 03:20\n\n此邮件由监控系统自动发出。",
    "提醒：你的账号于今天 09:12 在新设备上登录（Windows 10 / 上海）。如果不是你本人操作，请立即修改密码。",
];

/// 收件箱里的邮件：最近 24 天每天三封，再往前零散铺到一年
pub fn inbox(now: DateTime<Local>) -> Vec<Mail> {
    let mut out = Vec::new();
    for i in 0..72u32 {
        let at = now - Duration::days((i / 3).into()) - Duration::hours(((i % 3) * 7).into());
        out.push(make(i + 1, at, i));
    }
    for k in 0..40u32 {
        let at = now - Duration::days(40 + i64::from(k) * 9) - Duration::hours(5);
        out.push(make(73 + k, at, 72 + k));
    }
    out
}

fn make(uid: u32, at: DateTime<Local>, i: u32) -> Mail {
    let (name, email) = SENDERS[(i % SENDERS.len() as u32) as usize];
    let subject = SUBJECTS[((i * 5) % SUBJECTS.len() as u32) as usize];
    let body = BODIES[(i % BODIES.len() as u32) as usize];
    Mail {
        uid,
        raw: build(name, email, subject, body, at, uid, i % 3 == 0, i % 6 == 0),
        seen: i % 3 == 2,
        bad_structure: false,
    }
}

fn b64(s: &str) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(s)
}

fn encoded(s: &str) -> String {
    format!("=?UTF-8?B?{}?=", b64(s))
}

fn build(
    name: &str,
    email: &str,
    subject: &str,
    body: &str,
    at: DateTime<Local>,
    uid: u32,
    as_html: bool,
    with_file: bool,
) -> String {
    let date = at.format("%a, %d %b %Y %H:%M:%S %z");
    let text = format!(
        "Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{}",
        b64(&format!("{body}\n\n——\n{name}\n"))
    );
    let html = format!(
        "Content-Type: text/html; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{}",
        b64(&format!(
            "<html><body style=\"font-family:Segoe UI,Microsoft YaHei,sans-serif;color:#222\">\
             <div style=\"color:#c0392b;font-weight:600\">{body}</div>\
             <p>相关材料请看附件，也可以<a href=\"https://example.com/docs/{uid}\">在网页上打开</a>。</p>\
             <p style=\"color:#888\">—— {name}</p>\
             <img src=\"https://img.mock.test/banner-{uid}.png\" width=\"480\" height=\"80\"></body></html>"
        ))
    );
    let body_part = if as_html {
        format!(
            "Content-Type: multipart/alternative; boundary=\"----mh-alt-{uid}\"\r\n\r\n\
             ------mh-alt-{uid}\r\n{text}\r\n------mh-alt-{uid}\r\n{html}\r\n------mh-alt-{uid}--\r\n"
        )
    } else {
        text
    };
    let file_part = || {
        let pdf = pdf(uid);
        format!(
            "\r\n------mh-mix-{uid}\r\nContent-Type: application/pdf; name=\"invoice-{uid}.pdf\"\r\n\
             Content-Disposition: attachment; filename=\"invoice-{uid}.pdf\"\r\n\
             Content-Transfer-Encoding: base64\r\n\r\n{}",
            b64(&pdf)
        )
    };
    let head = format!(
        "From: {encoded_name} <{email}>\r\nTo: {encoded_me} <me@test.local>\r\nSubject: {encoded_subject}\r\n\
         Date: {date}\r\nMessage-ID: <mock{uid}@mailhub.test>\r\nMIME-Version: 1.0\r\n",
        encoded_name = encoded(name),
        encoded_me = encoded("我"),
        encoded_subject = encoded(subject),
    );
    if with_file {
        format!(
            "{head}Content-Type: multipart/mixed; boundary=\"----mh-mix-{uid}\"\r\n\r\n\
             ------mh-mix-{uid}\r\n{body_part}{file}\r\n------mh-mix-{uid}--\r\n",
            file = file_part()
        )
    } else {
        format!("{head}{body_part}")
    }
}

/// 一份最小可用的 PDF（文字内容重复几遍，让体积像真的附件）
fn pdf(uid: u32) -> String {
    let lines: String = (0..120).map(|i| format!("BT /F1 12 Tf 50 740 {} Td (Invoice {uid} line {i}) Tj ET\n", -(i as i32) * 14)).collect();
    let content = format!("BT /F1 20 Tf 50 780 Td (MailHub mock invoice {uid}) Tj ET\n{lines}");
    format!(
        "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n\
         3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]/Contents 4 0 R/Resources<</Font<</F1 5 0 R>>>>>>endobj\n\
         4 0 obj<</Length {}>>stream\n{}\nendstream endobj\n5 0 obj<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>endobj\n\
         trailer<</Root 1 0 R/Size 6>>\n%%EOF\n",
        content.len(),
        content
    )
}
