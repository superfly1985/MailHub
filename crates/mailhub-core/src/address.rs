//! 邮件地址：解析、格式化、展示。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default, Hash)]
pub struct Addr {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub email: String,
}

impl Addr {
    pub fn new(name: impl Into<String>, email: impl Into<String>) -> Self {
        Self {
            name: name.into().trim().to_string(),
            email: email.into().trim().to_string(),
        }
    }

    pub fn email_only(email: impl Into<String>) -> Self {
        Self {
            name: String::new(),
            email: email.into().trim().to_string(),
        }
    }

    /// 显示名：有名字用名字，否则用邮箱。
    pub fn display(&self) -> &str {
        if self.name.is_empty() {
            &self.email
        } else {
            &self.name
        }
    }

    /// 头像/列表用的首字。
    pub fn initial(&self) -> String {
        let src: String = if !self.name.is_empty() {
            self.name.chars().take(1).collect()
        } else {
            self.email.chars().take(1).collect()
        };
        if src.is_empty() {
            return "#".to_string();
        }
        src.to_uppercase()
    }

    pub fn domain(&self) -> Option<&str> {
        let (_, d) = self.email.rsplit_once('@')?;
        if d.is_empty() {
            None
        } else {
            Some(d)
        }
    }

    /// 宽松校验：至少 `a@b` 的形态，域名里带个点。
    pub fn is_valid(&self) -> bool {
        match self.email.rsplit_once('@') {
            Some((local, domain)) => {
                !local.is_empty()
                    && !local.contains(char::is_whitespace)
                    && domain.contains('.')
                    && !domain.starts_with('.')
                    && !domain.ends_with('.')
                    && !domain.contains(char::is_whitespace)
            }
            None => false,
        }
    }

    /// RFC 5322 的展示形式：`Name <a@b>`；名字里有特殊字符时加引号。
    pub fn to_rfc2822(&self) -> String {
        if self.name.is_empty() {
            return format!("<{}>", self.email);
        }
        let specials = |c: char| c.is_ascii_control() || "()< >[ ]:;@\\,.\"".contains(c);
        let needs_quote = self.name.starts_with(' ')
            || self.name.ends_with(' ')
            || self.name.chars().any(specials);
        if needs_quote {
            let escaped = self.name.replace('\\', "\\\\").replace('"', "\\\"");
            format!("\"{escaped}\" <{}>", self.email)
        } else {
            format!("{} <{}>", self.name, self.email)
        }
    }

    /// 用户在收件人输入框里写的各种形态：`a@b`、`Name <a@b>`、`"Name" <a@b>`。
    pub fn parse_one(s: &str) -> Option<Addr> {
        let s = s.trim();
        if s.is_empty() {
            return None;
        }
        match (s.find('<'), s.rfind('>')) {
            (Some(lt), Some(gt)) if gt > lt => {
                let mut name = s[..lt].trim().to_string();
                if name.len() >= 2 && name.starts_with('"') && name.ends_with('"') {
                    name = name[1..name.len() - 1].replace("\\\"", "\"").replace("\\\\", "\\");
                }
                let email = s[lt + 1..gt].trim().to_string();
                Some(Addr { name, email })
            }
            _ => Some(Addr {
                name: String::new(),
                email: s.to_string(),
            }),
        }
    }
}

/// 解析地址列表（To/Cc 头或输入框内容），逗号分隔，忽略引号和尖括号内部的逗号。
pub fn parse_list(s: &str) -> Vec<Addr> {
    split_list(s)
        .into_iter()
        .filter_map(|s| Addr::parse_one(&s))
        .filter(|a| !a.email.is_empty())
        .collect()
}

/// 按顶层逗号切分；分号结尾的群组名一并去掉。
pub fn split_list(s: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut depth = 0usize;
    for ch in s.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                cur.push(ch);
            }
            '<' if !in_quotes => {
                depth += 1;
                cur.push(ch);
            }
            '>' if !in_quotes => {
                depth = depth.saturating_sub(1);
                cur.push(ch);
            }
            ',' if !in_quotes && depth == 0 => {
                parts.push(std::mem::take(&mut cur));
            }
            ';' if !in_quotes && depth == 0 => {
                cur.push(',');
            }
            _ => cur.push(ch),
        }
    }
    if !cur.trim().is_empty() {
        parts.push(cur);
    }
    // "Group: a@b" 形态去掉群组名
    parts
        .into_iter()
        .map(|p| match (p.find(':'), p.find('<')) {
            (Some(colon), lt) if lt.map(|l| colon < l).unwrap_or(true) && !p.contains('"') => {
                p[colon + 1..].trim().to_string()
            }
            _ => p.trim().to_string(),
        })
        .filter(|p| !p.is_empty())
        .collect()
}

pub fn to_json(list: &[Addr]) -> String {
    serde_json::to_string(list).unwrap_or_else(|_| "[]".into())
}

pub fn from_json(s: &str) -> Vec<Addr> {
    serde_json::from_str(s).unwrap_or_default()
}

/// 纯文本形式，供列表展示和检索。
pub fn to_text(list: &[Addr]) -> String {
    list.iter()
        .map(|a| {
            if a.name.is_empty() || a.name.eq_ignore_ascii_case(&a.email) {
                a.email.clone()
            } else {
                format!("{} <{}>", a.name, a.email)
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// 头像配色：按邮箱稳定地取一种，不随刷新变化。
pub fn avatar_color(email: &str) -> &'static str {
    const PALETTE: [&str; 8] = [
        "#2f6fed", "#0ea5a4", "#e0693c", "#8b5cf6", "#d6456e", "#3f9142", "#b7791f", "#52606d",
    ];
    let hash = email
        .to_ascii_lowercase()
        .bytes()
        .fold(0u32, |acc, b| acc.wrapping_mul(31).wrapping_add(b as u32));
    PALETTE[(hash as usize) % PALETTE.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_various_forms() {
        assert_eq!(Addr::parse_one("a@b.com").unwrap(), Addr::email_only("a@b.com"));
        assert_eq!(Addr::parse_one("张三 <z@s.com>").unwrap(), Addr::new("张三", "z@s.com"));
        assert_eq!(Addr::parse_one("\"Doe, John\" <j@d.com>").unwrap(), Addr::new("Doe, John", "j@d.com"));
    }

    #[test]
    fn parses_lists() {
        let list = parse_list(r#""Doe, John" <j@d.com>, 张三 <z@s.com>, only@x.com, "Undisclosed:Recipient:;" <u@x.com>"#);
        assert_eq!(list.len(), 4);
        assert_eq!(list[0], Addr::new("Doe, John", "j@d.com"));
        assert_eq!(list[3], Addr::new("Undisclosed:Recipient:;", "u@x.com"));
    }

    #[test]
    fn formats() {
        assert_eq!(Addr::email_only("a@b").to_rfc2822(), "<a@b>");
        assert_eq!(Addr::new("Zhang", "a@b").to_rfc2822(), "Zhang <a@b>");
        assert_eq!(Addr::new("Doe, John", "a@b").to_rfc2822(), "\"Doe, John\" <a@b>");
        assert_eq!(Addr::new("", "a@b").display(), "a@b");
        assert_eq!(Addr::new("付立业", "x@163.com").initial(), "付");
    }

    #[test]
    fn validates() {
        assert!(Addr::email_only("a@b.com").is_valid());
        assert!(!Addr::email_only("ab.com").is_valid());
        assert!(!Addr::email_only("a b@c.com").is_valid());
        assert_eq!(Addr::email_only("a@b.com").domain(), Some("b.com"));
    }

    #[test]
    fn json_roundtrip() {
        let list = vec![Addr::new("a", "a@b.com")];
        assert_eq!(from_json(&to_json(&list)), list);
        assert_eq!(from_json("garbage"), Vec::<Addr>::new());
    }

    #[test]
    fn avatar_color_is_stable() {
        assert_eq!(avatar_color("a@b.com"), avatar_color("A@B.COM"));
        assert_ne!(avatar_color("a"), avatar_color("b"));
    }
}
