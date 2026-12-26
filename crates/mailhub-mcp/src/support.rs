//! 工具共用的参数整理：地址解析、分页、查询串、附件路径。

use std::path::PathBuf;

use mailhub_core::address::{self, Addr};
use rmcp::ErrorData;
use serde_json::{Value, json};

pub fn invalid(msg: impl Into<String>) -> ErrorData {
    ErrorData::invalid_params(msg.into(), None)
}

pub fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

/// 接口返回的地址对象 → Addr
pub fn addr_of(v: &Value) -> Addr {
    Addr::new(text(v, "name"), text(v, "email"))
}

/// role 参数 → 接口认的角色名；不填或 all = 不限文件夹
pub fn role(v: &Option<String>) -> Result<Option<&'static str>, ErrorData> {
    const ROLES: [&str; 6] = ["inbox", "sent", "drafts", "trash", "junk", "archive"];
    let Some(want) = v.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if want.eq_ignore_ascii_case("all") {
        return Ok(None);
    }
    ROLES
        .iter()
        .find(|r| r.eq_ignore_ascii_case(want))
        .copied()
        .map(Some)
        .ok_or_else(|| invalid(format!("不认识的文件夹 {want}，可用：inbox、sent、drafts、trash、junk、archive、all")))
}

/// (每页条数, 跳过几条)
pub fn paging(limit: Option<i64>, offset: Option<i64>) -> (i64, i64) {
    (limit.unwrap_or(20).clamp(1, 100), offset.unwrap_or(0).max(0))
}

pub fn push_opt(q: &mut Vec<(&'static str, String)>, key: &'static str, v: &Option<String>) {
    if let Some(v) = v.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        q.push((key, v.to_string()));
    }
}

pub fn push_flag(q: &mut Vec<(&'static str, String)>, key: &'static str, v: Option<bool>) {
    if v == Some(true) {
        q.push((key, "true".to_string()));
    }
}

pub fn push_num<T: ToString>(q: &mut Vec<(&'static str, String)>, key: &'static str, v: Option<T>) {
    if let Some(v) = v {
        q.push((key, v.to_string()));
    }
}

/// `"a@b.com"` / `"张三 <a@b.com>"` → 地址；一项里逗号分开写多个也认。有不合法的整批报出来
pub fn parse_addresses(list: &[String], field: &str) -> Result<Vec<Addr>, ErrorData> {
    let mut out = Vec::new();
    let mut bad = Vec::new();
    for raw in list {
        let parsed = address::parse_list(raw);
        if parsed.is_empty() {
            if !raw.trim().is_empty() {
                bad.push(raw.trim().to_string());
            }
            continue;
        }
        for addr in parsed {
            if addr.is_valid() {
                out.push(addr);
            } else {
                bad.push(addr.email);
            }
        }
    }
    if !bad.is_empty() {
        return Err(invalid(format!("{field} 里有格式不对的地址: {}", bad.join("、"))));
    }
    Ok(out)
}

/// 附件路径 → 发送接口要的 `{path, name, size}`；读不到的路径整批报出来
pub fn collect_attachments(paths: &[String]) -> Result<Vec<Value>, ErrorData> {
    let mut out = Vec::new();
    let mut bad = Vec::new();
    for raw in paths {
        let p = expand_home(raw);
        match std::fs::metadata(&p) {
            Ok(m) if m.is_file() => out.push(json!({
                "path": p.to_string_lossy(),
                "name": p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                "size": m.len(),
            })),
            Ok(_) => bad.push(format!("{raw}（是目录）")),
            Err(_) => bad.push(raw.trim().to_string()),
        }
    }
    if !bad.is_empty() {
        return Err(invalid(format!("附件读不到: {}", bad.join("；"))));
    }
    Ok(out)
}

/// 开头的 `~` 换成用户主目录
fn expand_home(raw: &str) -> PathBuf {
    let raw = raw.trim();
    let rest = raw.strip_prefix("~/").or_else(|| raw.strip_prefix('~'));
    match rest {
        Some(rest) => dirs::home_dir().unwrap_or_else(|| PathBuf::from(".")).join(rest.trim_start_matches(['/', '\\'])),
        None => PathBuf::from(raw),
    }
}

/// 报错时列出的文件夹清单
pub fn folder_menu(folders: &[Value]) -> String {
    folders
        .iter()
        .map(|f| format!("{}（{}，id {}）", text(f, "display_name"), text(f, "role"), f["id"]))
        .collect::<Vec<_>>()
        .join("、")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_accept_both_spellings() {
        let list = parse_addresses(&["a@b.com".into(), "张三 <z@m.com>".into(), "x@y.com, w@v.com".into()], "to").unwrap();
        assert_eq!(list.len(), 4);
        assert_eq!(list[1].name, "张三");
        let err = parse_addresses(&["不是邮箱".into(), "nodot@localhost".into()], "cc").unwrap_err();
        assert!(err.message.to_string().contains("不是邮箱、nodot@localhost"), "{}", err.message);
    }

    #[test]
    fn roles_are_case_insensitive() {
        assert_eq!(role(&Some("Inbox".into())).unwrap(), Some("inbox"));
        assert_eq!(role(&Some("all".into())).unwrap(), None);
        assert_eq!(role(&None).unwrap(), None);
        assert!(role(&Some("nope".into())).is_err());
    }

    #[test]
    fn home_is_expanded() {
        if dirs::home_dir().is_none() {
            return;
        }
        assert_eq!(expand_home("~/a.txt"), dirs::home_dir().unwrap().join("a.txt"));
        assert_eq!(expand_home(" D:/x.pdf "), PathBuf::from("D:/x.pdf"));
    }

    #[test]
    fn missing_attachments_are_reported_together() {
        let err = collect_attachments(&["D:/nope/1.pdf".into(), "D:/nope/2.pdf".into()]).unwrap_err();
        assert!(err.message.to_string().contains("1.pdf") && err.message.to_string().contains("2.pdf"));
    }
}
