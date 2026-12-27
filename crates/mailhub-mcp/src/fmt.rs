//! 给 agent 看的输出：把主程序返回的结构压成关键字段，时间戳转成本地可读格式。

use chrono::TimeZone;
use serde_json::{Map, Value};

/// 时间戳（秒）→ 本地时间 `YYYY-MM-DD HH:MM`
pub fn time(sec: Option<i64>) -> Option<String> {
    chrono::Local
        .timestamp_opt(sec?, 0)
        .single()
        .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
}

/// 时间戳（秒）→ 本地日期 `YYYY-MM-DD`
pub fn time_date(sec: Option<i64>) -> Option<String> {
    chrono::Local
        .timestamp_opt(sec?, 0)
        .single()
        .map(|t| t.format("%Y-%m-%d").to_string())
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

fn flag(v: &Value, key: &str) -> bool {
    v[key].as_bool().unwrap_or(false)
}

/// `{"name","email"}` → `张三 <a@b.com>`；没有名字就只有邮箱
fn addr(name: &str, email: &str) -> String {
    if name.is_empty() || name == email {
        email.to_string()
    } else {
        format!("{name} <{email}>")
    }
}

pub fn addrs(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|list| list.iter().map(|a| addr(text(a, "name"), text(a, "email"))).collect())
        .unwrap_or_default()
}

/// 去掉值为 null 的字段，输出短一些
pub fn compact(v: &Value) -> Value {
    match v {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(_, v)| !v.is_null())
                .map(|(k, v)| (k.clone(), compact(v)))
                .collect::<Map<String, Value>>(),
        ),
        Value::Array(list) => Value::Array(list.iter().map(compact).collect()),
        other => other.clone(),
    }
}

pub fn to_text(v: &Value) -> String {
    serde_json::to_string_pretty(&compact(v)).unwrap_or_else(|_| "null".to_string())
}

/// 列表里的一封邮件：够判断"要不要点开"就行
pub fn brief(m: &Value) -> Value {
    serde_json::json!({
        "id": m["id"],
        "account": m["account_email"],
        "folder": m["folder_role"],
        "date": time(m["date"].as_i64()),
        "from": addr(text(m, "from_name"), text(m, "from_email")),
        "to": addrs(&m["to"]),
        "subject": m["subject"],
        "snippet": text(m, "snippet"),
        "unread": flag(m, "unread"),
        "starred": flag(m, "starred"),
        "attachments": m["attachment_count"],
    })
}

/// 邮件列表接口的返回 → 带"还有没有下一页"的一页
pub fn page(v: &Value, offset: i64) -> String {
    let items: Vec<Value> = v["messages"].as_array().map(|l| l.iter().map(brief).collect()).unwrap_or_default();
    let total = v["total"].as_i64().unwrap_or(0);
    let end = offset + items.len() as i64;
    to_text(&serde_json::json!({
        "total": total,
        "returned": items.len(),
        "offset": offset,
        "has_more": end < total,
        "next_offset": if end < total { Some(end) } else { None },
        "messages": items,
    }))
}

/// 一封邮件的完整内容。正文超过 `max_chars` 个字符就截断并说明
pub fn detail(v: &Value, max_chars: usize, with_html: bool) -> String {
    let html = text(v, "body_html");
    let mut body = text(v, "body_text").to_string();
    if body.trim().is_empty() && !html.trim().is_empty() {
        body = mailhub_core::text::html_to_text(html);
    }
    let chars = body.chars().count();
    let truncated = chars > max_chars;
    if truncated {
        body = body.chars().take(max_chars).collect::<String>() + "\n……（正文已截断，调大 max_chars 可以读完整）";
    }
    let attachments: Vec<Value> = v["attachments"]
        .as_array()
        .map(|list| {
            list.iter()
                .map(|a| {
                    serde_json::json!({
                        "id": a["id"],
                        "filename": a["filename"],
                        "size": a["size"],
                        "content_type": a["content_type"],
                        "inline": flag(a, "inline"),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let mut out = serde_json::json!({
        "id": v["id"],
        "account": v["account_email"],
        "folder": v["folder_role"],
        "message_id": v["message_id"],
        "in_reply_to": v["in_reply_to"],
        "references": v["references"],
        "date": time(v["date"].as_i64()),
        "from": addr(text(v, "from_name"), text(v, "from_email")),
        "to": addrs(&v["to"]),
        "cc": addrs(&v["cc"]),
        "bcc": addrs(&v["bcc"]),
        "reply_to": addrs(&v["reply_to"]),
        "subject": text(v, "subject"),
        "unread": flag(v, "unread"),
        "starred": flag(v, "starred"),
        "answered": flag(v, "answered"),
        "forwarded": flag(v, "forwarded"),
        "attachments": attachments,
        "body_chars": chars,
        "body_truncated": truncated,
        "body": body,
    });
    if with_html {
        out["html"] = Value::String(html.to_string());
    }
    to_text(&out)
}

/// 账号列表：每个账号带上各自的文件夹（文件夹 id 供 mail_manage 的 move 使用）
pub fn accounts(list: &[Value], folders_by_account: &[(String, Vec<Value>)]) -> String {
    let accounts: Vec<Value> = list
        .iter()
        .map(|a| {
            let id = text(a, "id").to_string();
            let folders: Vec<Value> = folders_by_account
                .iter()
                .find(|(account_id, _)| *account_id == id)
                .map(|(_, fs)| {
                    fs.iter()
                        .map(|f| {
                            serde_json::json!({
                                "id": f["id"],
                                "name": f["display_name"],
                                "role": f["role"],
                                "total": f["total"],
                                "unread": f["unread"],
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            serde_json::json!({
                "id": a["id"],
                "email": a["email"],
                "label": text(a, "label"),
                "display_name": text(a, "display_name"),
                "provider": a["provider"],
                "is_default": flag(a, "is_default"),
                "enabled": flag(a, "enabled"),
                // false = 云端恢复过但本机还没存授权码，连不上多半是这个原因
                "has_credentials": flag(a, "has_password"),
                "state": a["status"]["state"],
                "status_message": a["status"]["message"],
                "unread": a["unread"],
                "last_sync": time(a["status"]["last_sync"].as_i64()),
                "folders": folders,
            })
        })
        .collect();
    let default_id = list
        .iter()
        .find(|a| flag(a, "is_default"))
        .map(|a| a["id"].clone())
        .unwrap_or(Value::Null);
    to_text(&serde_json::json!({ "default_account_id": default_id, "accounts": accounts }))
}

pub fn contact(c: &Value) -> Value {
    serde_json::json!({
        "id": c["id"],
        "name": c["name"],
        "email": c["email"],
        "note": c["note"],
        "group": c["group"],
        // manual 手工添加 | import 导入 | auto 从邮件往来自动收集
        "source": c["source"],
        "hit_count": c["hit_count"],
        // false = 已停用：写信联想不再带出
        "enabled": c["enabled"],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn message() -> Value {
        json!({
            "id": 7, "account_email": "a@163.com", "folder_role": "inbox",
            "date": 1_700_000_000, "from_name": "张三", "from_email": "z@m.com",
            "to": [{ "name": "", "email": "a@163.com" }], "subject": "发票", "snippet": "见附件",
            "unread": true, "starred": false, "attachment_count": 1, "total": 1,
            "body_text": "", "body_html": "<p>你好 <b>世界</b></p>",
            "attachments": [{ "id": 3, "filename": "a.pdf", "size": 12, "content_type": "application/pdf", "inline": false }],
            "references": [], "message_id": "<x@y>",
        })
    }

    #[test]
    fn list_items_keep_only_what_matters() {
        let v = json!({ "messages": [message()], "total": 1 });
        let page: Value = serde_json::from_str(&page(&v, 0)).unwrap();
        assert_eq!(page["has_more"], false);
        assert_eq!(page["messages"][0]["from"], "张三 <z@m.com>");
        assert_eq!(page["messages"][0]["to"], json!(["a@163.com"]));
        assert!(page["messages"][0].get("uid").is_none());
    }

    #[test]
    fn detail_falls_back_to_html_and_truncates_by_chars() {
        let full: Value = serde_json::from_str(&detail(&message(), 10_000, false)).unwrap();
        assert!(full["body"].as_str().unwrap().contains("世界"));
        assert!(full.get("html").is_none());
        assert_eq!(full["attachments"][0]["filename"], "a.pdf");

        let cut: Value = serde_json::from_str(&detail(&message(), 2, false)).unwrap();
        assert_eq!(cut["body_truncated"], true);
        assert_eq!(cut["body_chars"], full["body_chars"]);
    }

    #[test]
    fn accounts_show_credential_state() {
        let a = json!({
            "id": "a1", "email": "a@163.com", "label": "a", "display_name": "甲",
            "provider": "163", "is_default": true, "enabled": true,
            "status": { "state": "idle" }, "unread": 2, "has_password": true,
        });
        let out: Value = serde_json::from_str(&accounts(&[a], &[])).unwrap();
        assert_eq!(out["default_account_id"], "a1");
        assert_eq!(out["accounts"][0]["has_credentials"], true);
        // 没同步过的账号：空字段直接省掉
        assert!(out["accounts"][0].get("last_sync").is_none());
    }

    #[test]
    fn nulls_are_dropped() {
        let v = compact(&json!({ "a": null, "b": { "c": null, "d": 1 }, "e": [null, 2] }));
        assert_eq!(v, json!({ "b": { "d": 1 }, "e": [null, 2] }));
    }
}
