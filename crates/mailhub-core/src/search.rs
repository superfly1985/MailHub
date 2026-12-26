//! 检索：查询语法解析 + 中文全文索引的分词处理。
//!
//! SQLite 自带的 unicode61 分词器不会拆中文（整段连续汉字算一个词），
//! 所以入库时在每个汉字两边补空格，查询时把汉字串转成逐字的短语匹配，
//! 这样"发票"能命中"发票"、"开发票"、"发票，合同"等任意位置。

#[derive(Debug, Default, Clone, PartialEq)]
pub struct ParsedQuery {
    /// FTS5 MATCH 表达式
    pub text: Option<String>,
    pub from: Vec<String>,
    pub to: Vec<String>,
    pub subject: Vec<String>,
    pub unread: Option<bool>,
    pub starred: Option<bool>,
    pub attachments: Option<bool>,
    /// 起始时间（秒，含）
    pub after: Option<i64>,
    /// 结束时间（秒，不含）
    pub before: Option<i64>,
    pub account: Vec<String>,
    pub folder: Vec<String>,
}

impl ParsedQuery {
    pub fn is_empty(&self) -> bool {
        self == &ParsedQuery::default()
    }
}

pub fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F
            | 0x30000..=0x3134F | 0xFF66..=0xFF9D
    )
}

/// 入索引前的文本：每个汉字两侧补空格。
pub fn fts_text(s: &str) -> String {
    if !s.chars().any(is_cjk) {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len() + 16);
    for ch in s.chars() {
        if is_cjk(ch) {
            out.push(' ');
            out.push(ch);
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RunKind {
    Cjk,
    Word,
}

struct Run {
    kind: RunKind,
    text: String,
}

/// 把一段文字切成"汉字串 / 字母数字串"两种片段。
/// 标点是分隔：`zhang.san@x.com` 切成 4 段，和 unicode61 分词器的结果一致。
fn split_runs(s: &str) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    let mut sep = false;
    for ch in s.chars() {
        let kind = if is_cjk(ch) {
            RunKind::Cjk
        } else if ch.is_alphanumeric() {
            RunKind::Word
        } else {
            sep = true;
            continue;
        };
        match runs.last_mut() {
            Some(r) if r.kind == kind && !sep => r.text.push(ch),
            _ => runs.push(Run {
                kind,
                text: ch.to_string(),
            }),
        }
        sep = false;
    }
    runs
}

/// 一个检索词：内容 + 是否被引号包住（引号里的词不做前缀匹配）。
pub struct Term(pub String, pub bool);

/// 按空白切词，引号里的内容算一个词。
pub fn tokenize(text: &str) -> Vec<Term> {
    let mut out = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_whitespace() {
            i += 1;
            continue;
        }
        let (value, quoted, next) = read_value(&chars, i);
        if !value.is_empty() {
            out.push(Term(value, quoted));
        }
        i = next;
    }
    out
}

/// 生成 FTS5 MATCH 表达式；没有可检索内容时返回 None。
/// 多个词之间是 AND；最后一个没加引号的纯英文/数字词按前缀匹配，方便边输入边搜。
pub fn build_match(text: &str) -> Option<String> {
    build_match_terms(&tokenize(text))
}

pub fn build_match_terms(terms: &[Term]) -> Option<String> {
    let mut out: Vec<String> = Vec::new();
    let total = terms.len();
    for (idx, Term(inner, quoted)) in terms.iter().enumerate() {
        let runs = split_runs(inner);
        if runs.is_empty() {
            continue;
        }
        let mut parts: Vec<(RunKind, String)> = Vec::new();
        for run in &runs {
            if run.kind == RunKind::Cjk {
                for ch in run.text.chars() {
                    parts.push((RunKind::Cjk, ch.to_string()));
                }
            } else {
                parts.push((RunKind::Word, run.text.to_lowercase()));
            }
        }
        let is_last = idx + 1 == total;
        if !quoted && parts.len() == 1 && parts[0].0 == RunKind::Word && is_last {
            out.push(format!("\"{}\"*", escape_term(&parts[0].1)));
        } else {
            let phrase: Vec<String> = parts.iter().map(|(_, p)| escape_term(p)).collect();
            out.push(format!("\"{}\"", phrase.join(" ")));
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out.join(" AND "))
    }
}

fn escape_term(s: &str) -> String {
    s.replace('"', "")
}

/// 解析搜索框输入。支持 `from:` `to:` `subject:` `is:unread|read|starred` `has:attachment`
/// `after:` `before:`（YYYY-MM-DD / Nd 相对天数 / today）`account:` `folder:`，其余按全文检索。
pub fn parse_query(q: &str) -> ParsedQuery {
    let mut p = ParsedQuery::default();
    let mut text: Vec<Term> = Vec::new();
    let now = chrono::Local::now().timestamp();
    for (key, Term(v, quoted)) in lex(q) {
        if v.is_empty() {
            continue;
        }
        match key.as_deref() {
            Some("from") => p.from.push(v),
            Some("to") => p.to.push(v),
            Some("subject") => p.subject.push(v),
            Some("is") | Some("label") => match v.to_ascii_lowercase().as_str() {
                "unread" | "unseen" => p.unread = Some(true),
                "read" | "seen" => p.unread = Some(false),
                "starred" | "flagged" | "star" => p.starred = Some(true),
                "unstarred" | "unflagged" => p.starred = Some(false),
                "attachment" | "attachments" => p.attachments = Some(true),
                _ => text.push(Term(v, quoted)),
            },
            Some("has") => match v.to_ascii_lowercase().as_str() {
                "attachment" | "attachments" => p.attachments = Some(true),
                _ => text.push(Term(format!("has:{v}"), false)),
            },
            Some("after") | Some("since") => {
                if let Some(t) = parse_date(&v, now) {
                    p.after = Some(t);
                }
            }
            Some("before") | Some("until") => {
                if let Some(t) = parse_date(&v, now) {
                    p.before = Some(t + 86_400);
                }
            }
            Some("account") | Some("acct") => p.account.push(v),
            Some("folder") => p.folder.push(v),
            // 不认识的 key 当普通文字
            Some(other) => text.push(Term(format!("{other}:{v}"), false)),
            None => text.push(Term(v, quoted)),
        }
    }
    p.text = build_match_terms(&text);
    p
}

/// 切出 (可选的 key, 值)。引号里的内容不会被空格切开，`key:` 后面跟引号同理。
fn lex(q: &str) -> Vec<(Option<String>, Term)> {
    let mut out = Vec::new();
    let chars: Vec<char> = q.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_whitespace() {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '_' || chars[j] == '-') {
            j += 1;
        }
        if j > i && j < chars.len() && chars[j] == ':' {
            let key = chars[i..j].iter().collect::<String>().to_ascii_lowercase();
            let (value, quoted, next) = read_value(&chars, j + 1);
            out.push((Some(key), Term(value, quoted)));
            i = next;
            continue;
        }
        let (value, quoted, next) = read_value(&chars, i);
        out.push((None, Term(value, quoted)));
        i = next;
    }
    out
}

/// 从 `start` 读到下一个顶层空格；以引号开头则读到闭合引号（引号本身去掉）。
/// 返回 (值, 是否带引号, 下一个位置)。
fn read_value(chars: &[char], start: usize) -> (String, bool, usize) {
    if start >= chars.len() {
        return (String::new(), false, start);
    }
    let mut out = String::new();
    if chars[start] == '"' {
        let mut i = start + 1;
        while i < chars.len() {
            let c = chars[i];
            if c == '\\' && i + 1 < chars.len() && chars[i + 1] == '"' {
                out.push('"');
                i += 2;
                continue;
            }
            if c == '"' {
                i += 1;
                break;
            }
            out.push(c);
            i += 1;
        }
        return (out, true, i);
    }
    let mut i = start;
    while i < chars.len() && !chars[i].is_whitespace() {
        out.push(chars[i]);
        i += 1;
    }
    (out, false, i)
}

/// 把 `2026-01-02` / `20260102` / `3d` / `2w` / `today` 这样的日期描述转成当天零点的时间戳。
pub fn parse_date(v: &str, now: i64) -> Option<i64> {
    use chrono::{Duration, TimeZone};
    let v = v.trim().to_ascii_lowercase();
    let today = chrono::Local.timestamp_opt(now, 0).single()?.date_naive();
    let date = match v.as_str() {
        "today" => today,
        "yesterday" => today - Duration::days(1),
        _ => parse_relative(&v, today).or_else(|| parse_absolute(&v))?,
    };
    Some(day_start(date))
}

fn day_start(d: chrono::NaiveDate) -> i64 {
    use chrono::TimeZone;
    let naive = d.and_hms_opt(0, 0, 0).unwrap();
    chrono::Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|t| t.timestamp())
        .unwrap_or_else(|| naive.and_utc().timestamp())
}

fn parse_relative(v: &str, today: chrono::NaiveDate) -> Option<chrono::NaiveDate> {
    use chrono::Duration;
    let (num, unit) = v.split_at(v.find(|c: char| !c.is_ascii_digit())?);
    let n: i64 = num.parse().ok()?;
    if n > 3650 {
        return None;
    }
    match unit {
        "d" | "day" | "days" => Some(today - Duration::days(n)),
        "w" | "week" | "weeks" => Some(today - Duration::weeks(n)),
        "m" | "month" | "months" => Some(today - Duration::days(n * 30)),
        _ => None,
    }
}

/// `20260102` / `202601` / `2026`，中间带不带分隔符都行。
fn parse_absolute(v: &str) -> Option<chrono::NaiveDate> {
    use chrono::NaiveDate;
    let digits: String = v.chars().filter(|c| c.is_ascii_digit()).collect();
    match digits.len() {
        8 => NaiveDate::parse_from_str(&digits, "%Y%m%d").ok(),
        6 => {
            let (y, m) = digits.split_at(4);
            NaiveDate::from_ymd_opt(y.parse().ok()?, m.parse().ok()?, 1)
        }
        4 => NaiveDate::from_ymd_opt(digits.parse().ok()?, 1, 1),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cjk_text_is_spaced() {
        assert_eq!(fts_text("发票invoice"), " 发  票 invoice");
        assert_eq!(fts_text("plain text"), "plain text");
    }

    #[test]
    fn builds_phrase_for_chinese() {
        assert_eq!(build_match("发票").unwrap(), "\"发 票\"");
        assert_eq!(build_match("发票 合同").unwrap(), "\"发 票\" AND \"合 同\"");
        assert_eq!(build_match("发票invoice").unwrap(), "\"发 票 invoice\"");
        assert!(build_match("，。").is_none());
        assert!(build_match("").is_none());
    }

    #[test]
    fn latin_terms_are_prefix_on_last_word() {
        assert_eq!(build_match("inv").unwrap(), "\"inv\"*");
        assert_eq!(build_match("Quarterly report").unwrap(), "\"quarterly\" AND \"report\"*");
        assert_eq!(build_match("\"exact phrase\" x").unwrap(), "\"exact phrase\" AND \"x\"*");
        // 引号里的单个词不做前缀
        assert_eq!(build_match("report \"inv\"").unwrap(), "\"report\" AND \"inv\"");
    }

    #[test]
    fn email_addresses_match_adjacent_tokens() {
        assert_eq!(build_match("zhang.san@example.com").unwrap(), "\"zhang san example com\"");
    }

    #[test]
    fn parses_filters() {
        let p = parse_query("from:张三 is:unread 发票 has:attachment after:3d");
        assert_eq!(p.from, vec!["张三"]);
        assert_eq!(p.unread, Some(true));
        assert_eq!(p.attachments, Some(true));
        assert!(p.after.is_some());
        assert_eq!(p.text.unwrap(), "\"发 票\"");
    }

    #[test]
    fn quoted_values_stay_together() {
        let p = parse_query("subject:\"项目 周报\" to:\"Li, Na\"");
        assert_eq!(p.subject, vec!["项目 周报"]);
        assert_eq!(p.to, vec!["Li, Na"]);
        assert!(p.text.is_none());
        let p = parse_query("\"项目 周报\" inv");
        assert_eq!(p.text.unwrap(), "\"项 目 周 报\" AND \"inv\"*");
    }

    #[test]
    fn unknown_keys_become_text() {
        let p = parse_query("http://example.com is:bogus");
        assert_eq!(p.text.unwrap(), "\"http example com\" AND \"bogus\"*");
        let p = parse_query("foo:bar");
        assert_eq!(p.text.unwrap(), "\"foo bar\"");
    }

    #[test]
    fn dates() {
        let now = 1_768_000_000; // 2026-01-08 (UTC) 附近
        let d = parse_date("2026-01-02", now).unwrap();
        let day = parse_date("2026-01-03", now).unwrap();
        assert_eq!(day - d, 86_400);
        assert!(parse_date("today", now).unwrap() > now - 86_400);
        assert!(parse_date("7d", now).unwrap() < now - 6 * 86_400);
        assert!(parse_date("nonsense", now).is_none());
    }
}
