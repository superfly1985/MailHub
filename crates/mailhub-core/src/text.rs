//! HTML 邮件的文本处理：转纯文本（用于检索和摘要）、轻量清洗、内嵌图片地址改写。

const BLOCK: &[&str] = &[
    "address", "article", "aside", "blockquote", "body", "caption", "center", "dd", "details",
    "dialog", "div", "dl", "dt", "fieldset", "figcaption", "figure", "footer", "form", "html",
    "legend", "main", "menu", "nav", "ol", "p", "pre", "section", "summary", "table", "tbody",
    "thead", "tfoot", "tr", "ul",
];

/// 把 HTML 转成适合阅读和检索的纯文本。
pub fn html_to_text(html: &str) -> String {
    let mut raw = String::with_capacity(html.len());
    let mut skip: Option<String> = None;
    let mut i = 0;
    while let Some(lt) = html[i..].find('<') {
        let start = i + lt;
        if skip.is_none() && start > i {
            push_text(&mut raw, &html[i..start]);
        }
        let rest = &html[start..];
        if rest.starts_with("<!--") {
            i = match rest.find("-->") {
                Some(p) => start + p + 3,
                None => html.len(),
            };
            continue;
        }
        let Some(tag_end) = find_tag_end(rest) else {
            break;
        };
        let tag_src = &rest[1..tag_end - 1];
        let (closing, name) = split_tag_name(tag_src);
        let name = name.to_ascii_lowercase();
        i = start + tag_end;

        if let Some(cur) = &skip {
            if closing && *cur == name {
                skip = None;
            }
            continue;
        }
        let is_heading = name.len() == 2 && name.starts_with('h') && name.as_bytes()[1].is_ascii_digit();
        match name.as_str() {
            "script" | "style" | "head" | "title" | "svg" | "template" | "noscript" | "iframe"
            | "object" | "embed" => {
                if !closing {
                    skip = Some(name);
                }
            }
            "br" => raw.push('\n'),
            "hr" => raw.push_str("\n————————\n"),
            "li" => {
                if !closing {
                    raw.push_str("\n• ");
                }
            }
            "td" | "th" => raw.push('\t'),
            "img" => {
                if let Some(alt) = attr(tag_src, "alt") {
                    if !alt.trim().is_empty() {
                        raw.push('[');
                        raw.push_str(&html_escape::decode_html_entities(&alt));
                        raw.push_str("] ");
                    }
                }
            }
            _ if BLOCK.contains(&name.as_str()) || is_heading => raw.push('\n'),
            _ => {}
        }
    }
    if skip.is_none() && i < html.len() {
        push_text(&mut raw, &html[i..]);
    }
    normalize(&raw)
}

fn push_text(raw: &mut String, text: &str) {
    let decoded = html_escape::decode_html_entities(text);
    for ch in decoded.chars() {
        // 源码里的换行/制表只是排版空白，真正的换行只来自块级标签
        if matches!(ch, '\n' | '\r' | '\t') {
            raw.push(' ');
        } else {
            raw.push(ch);
        }
    }
}

fn normalize(s: &str) -> String {
    let s = s.replace('\u{00a0}', " ").replace('\r', "");
    let mut out = String::with_capacity(s.len());
    let mut blank = 0;
    for line in s.split('\n') {
        let mut l = String::new();
        let mut last_space = false;
        for ch in line.trim().chars() {
            if ch == ' ' || ch == '\t' {
                if !last_space {
                    l.push(ch);
                }
                last_space = true;
            } else {
                l.push(ch);
                last_space = false;
            }
        }
        let l = l.trim_end();
        if l.is_empty() {
            blank += 1;
            if blank == 1 && !out.is_empty() {
                out.push('\n');
            }
            continue;
        }
        blank = 0;
        out.push_str(l);
        out.push('\n');
    }
    out.trim().to_string()
}

/// 找到标签结束的 `>` 之后的位置；跳过引号里的 `>`。
fn find_tag_end(s: &str) -> Option<usize> {
    debug_assert!(s.starts_with('<'));
    let bytes = s.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = 1;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) => {
                if b == q {
                    quote = None;
                }
            }
            None => {
                if b == b'"' || b == b'\'' {
                    quote = Some(b);
                } else if b == b'>' {
                    return Some(i + 1);
                }
            }
        }
        i += 1;
    }
    None
}

/// `<a href="x">` → (是否闭合标签, 标签名)
fn split_tag_name(tag_src: &str) -> (bool, String) {
    let t = tag_src.trim_start();
    let (closing, t) = match t.strip_prefix('/') {
        Some(rest) => (true, rest),
        None => (false, t),
    };
    let name: String = t
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '!' || *c == '?')
        .collect();
    (closing, name)
}

/// 读取标签里的某个属性值（已反转义）。
fn attr(tag_src: &str, name: &str) -> Option<String> {
    for (k, v) in attrs(tag_src) {
        if k.eq_ignore_ascii_case(name) {
            return v.map(|s| html_escape::decode_html_entities(&s).into_owned());
        }
    }
    None
}

/// 解析标签属性：`a href="x" disabled` → [("href", Some("x")), ("disabled", None)]
fn attrs(tag_src: &str) -> Vec<(String, Option<String>)> {
    let s = tag_src.trim_start();
    let mut idx = s
        .char_indices()
        .find(|(_, c)| !(c.is_ascii_alphanumeric() || *c == '-' || *c == '!' || *c == '?'))
        .map(|(i, _)| i)
        .unwrap_or(s.len());
    let mut out = Vec::new();
    while idx < s.len() {
        while idx < s.len() && s.as_bytes()[idx].is_ascii_whitespace() {
            idx += 1;
        }
        if idx >= s.len() || s.as_bytes()[idx] == b'/' {
            break;
        }
        let start = idx;
        while idx < s.len() {
            let b = s.as_bytes()[idx];
            if b.is_ascii_whitespace() || b == b'=' || b == b'/' {
                break;
            }
            idx += 1;
        }
        let key = s[start..idx].to_ascii_lowercase();
        while idx < s.len() && s.as_bytes()[idx].is_ascii_whitespace() {
            idx += 1;
        }
        let mut value = None;
        if idx < s.len() && s.as_bytes()[idx] == b'=' {
            idx += 1;
            while idx < s.len() && s.as_bytes()[idx].is_ascii_whitespace() {
                idx += 1;
            }
            if idx < s.len() && (s.as_bytes()[idx] == b'"' || s.as_bytes()[idx] == b'\'') {
                let q = s.as_bytes()[idx];
                idx += 1;
                let vstart = idx;
                while idx < s.len() && s.as_bytes()[idx] != q {
                    idx += 1;
                }
                value = Some(s[vstart..idx].to_string());
                idx += 1;
            } else {
                let vstart = idx;
                while idx < s.len() && !s.as_bytes()[idx].is_ascii_whitespace() && s.as_bytes()[idx] != b'>' {
                    idx += 1;
                }
                value = Some(s[vstart..idx].to_string());
            }
        }
        out.push((key, value));
    }
    out
}

const DROP_ELEMENTS: &[&str] = &[
    "script", "iframe", "frame", "frameset", "object", "embed", "applet", "meta", "base", "link",
    "form", "input", "button", "textarea", "select", "noscript",
];
const URL_ATTRS: &[&str] = &[
    "href", "src", "action", "background", "poster", "data", "srcset", "xlink:href", "formaction",
];
/// 删除时连同内容一起丢弃的元素
const DROP_CONTENT: &[&str] = &[
    "script", "iframe", "object", "embed", "applet", "form", "button", "select", "textarea", "head",
    "svg", "template", "noscript", "title",
];

fn is_dangerous_url(v: &str) -> bool {
    let compact: String = v.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    compact.starts_with("javascript:")
        || compact.starts_with("vbscript:")
        || compact.starts_with("livescript:")
        || compact.starts_with("data:text/html")
}

/// 纵深防御式的清洗：前端已经用无脚本沙箱 + DOMPurify 渲染，这里再去掉明显危险的元素和属性，
/// 这样存进数据库的 HTML 本身就是干净的，MCP/导出时拿到的也是干净版本。
/// `<style>` 和行内样式保留，邮件的排版靠它们。
pub fn sanitize_html(html: &str) -> String {
    let mut out = String::with_capacity(html.len() + 64);
    let mut skip: Option<String> = None;
    let mut i = 0;
    while let Some(lt) = html[i..].find('<') {
        let start = i + lt;
        let rest = &html[start..];
        if skip.is_none() && start > i {
            out.push_str(&html[i..start]);
        }
        if rest.starts_with("<!--") {
            i = match rest.find("-->") {
                Some(p) => start + p + 3,
                None => html.len(),
            };
            continue;
        }
        let Some(tag_end) = find_tag_end(rest) else { break };
        let tag_src = &rest[1..tag_end - 1];
        let (closing, name) = split_tag_name(tag_src);
        let name = name.to_ascii_lowercase();
        i = start + tag_end;

        if let Some(cur) = &skip {
            if closing && *cur == name {
                skip = None;
            }
            continue;
        }
        if DROP_ELEMENTS.contains(&name.as_str()) {
            if !closing && DROP_CONTENT.contains(&name.as_str()) {
                skip = Some(name);
            }
            continue;
        }
        // 孤立的自闭合标签补成 XHTML 形式，避免 DOM 解析时把后续内容吞进去
        let unary = matches!(name.as_str(), "br" | "hr" | "img" | "wbr" | "col" | "area" | "source" | "track");
        if closing || name.is_empty() {
            out.push_str(&rest[..tag_end]);
            continue;
        }
        let mut rebuilt = String::with_capacity(tag_src.len() + 2);
        rebuilt.push('<');
        rebuilt.push_str(&name);
        for (k, v) in attrs(tag_src) {
            if k.starts_with("on") || k == "srcdoc" || k.is_empty() {
                continue;
            }
            let Some(v) = v else {
                rebuilt.push(' ');
                rebuilt.push_str(&k);
                continue;
            };
            let v = if URL_ATTRS.contains(&k.as_str()) {
                if is_dangerous_url(&v) {
                    "#".to_string()
                } else {
                    v
                }
            } else if k == "style" {
                scrub_style_url(&v)
            } else {
                v
            };
            rebuilt.push(' ');
            rebuilt.push_str(&k);
            rebuilt.push_str("=\"");
            rebuilt.push_str(&v.replace('"', "&quot;"));
            rebuilt.push('"');
        }
        if unary {
            rebuilt.push_str(" /");
        }
        rebuilt.push('>');
        out.push_str(&rebuilt);
    }
    if skip.is_none() && i < html.len() {
        out.push_str(&html[i..]);
    }
    out
}

fn scrub_style_url(v: &str) -> String {
    let lower = v.to_ascii_lowercase();
    let mut out = String::with_capacity(v.len());
    let mut i = 0;
    while let Some(pos) = lower[i..].find("javascript:") {
        let at = i + pos;
        out.push_str(&v[i..at]);
        out.push_str("about:");
        i = at + "javascript:".len();
    }
    out.push_str(&v[i..]);
    out
}

/// 把 `cid:` 内嵌图片引用改写成 MailHub 自己的资源地址，阅读时由应用按 content-id 取图。
pub fn rewrite_cid(html: &str, base: &str) -> String {
    if !html.to_ascii_lowercase().contains("cid:") {
        return html.to_string();
    }
    let lower = html.to_ascii_lowercase();
    let base = base.trim_end_matches('/');
    let mut out = String::with_capacity(html.len() + 64);
    let mut i = 0;
    while let Some(pos) = lower[i..].find("cid:") {
        let at = i + pos;
        out.push_str(&html[i..at]);
        let rest = &html[at + 4..];
        let end = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '>' | ')' | '(' | ',' | ';' | '|'))
            .unwrap_or(rest.len());
        let token = &rest[..end];
        if token.is_empty() {
            out.push_str("cid:");
            i = at + 4;
            continue;
        }
        out.push_str(base);
        out.push('/');
        out.push_str(&urlencode_cid(token));
        i = at + 4 + end;
    }
    out.push_str(&html[i..]);
    out
}

fn urlencode_cid(token: &str) -> String {
    let mut out = String::with_capacity(token.len());
    for b in token.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// 从 content-id（可能带尖括号）得到 URL 里用的 token。
pub fn cid_token(content_id: &str) -> String {
    urlencode_cid(content_id.trim().trim_start_matches('<').trim_end_matches('>'))
}

/// 生成列表里的一行摘要：取前几行非引用正文。
pub fn snippet(text: &str, max: usize) -> String {
    let joined: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('>'))
        .take(3)
        .collect();
    let s = joined.join("  ");
    if s.chars().count() <= max {
        return s;
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_basic_html() {
        let html = r#"<html><head><title>忽略</title><style>p{}</style></head><body><p>你好，<b>世界</b>！</p><ul><li>一</li><li>二</li></ul><div>第二段<br/>换行&amp;符号</div><script>alert(1)</script></body></html>"#;
        let text = html_to_text(html);
        assert_eq!(text, "你好，世界！\n\n• 一\n• 二\n\n第二段\n换行&符号");
    }

    #[test]
    fn handles_gt_inside_quotes() {
        let html = r#"<p>前</p><a href="x?a>b" title="t">链接文字</a><p>后</p>"#;
        assert_eq!(html_to_text(html), "前\n链接文字\n后");
    }

    #[test]
    fn table_cells_and_entities() {
        let html = "<table><tr><td>A&nbsp;B</td><td>2 &lt; 3</td></tr></table>";
        assert_eq!(html_to_text(html), "A B\t2 < 3");
    }

    #[test]
    fn sanitize_strips_scripts_and_handlers() {
        let html = r#"<p onclick="evil()" class="a">Hi <a href="javascript:alert(1)" target="_blank">x</a><script>var a=1;</script><img src="data:text/html,<script>" onerror=evil()><meta http-equiv="refresh" content="0"></p>"#;
        let out = sanitize_html(html);
        assert!(!out.contains("onclick"));
        assert!(!out.contains("evil"));
        assert!(!out.contains("var a=1"));
        assert!(!out.contains("javascript:"));
        assert!(!out.contains("<meta"));
        assert!(out.contains(r##"href="#"##));
        assert!(out.contains(r##"class="a""##));
        assert!(out.contains(r##"<img src="#" />"##));
    }

    #[test]
    fn sanitize_keeps_styles_and_tables() {
        let html = r#"<table style="color:red"><tr><td width="10">1</td></tr></table><div style="background:url(javascript:x)">a</div><style>.x{color:blue}</style>"#;
        let out = sanitize_html(html);
        assert!(out.contains(r#"style="color:red""#));
        assert!(out.contains(r#"width="10""#));
        assert!(out.contains("url(about:x)"));
        assert!(out.contains("<style>.x{color:blue}</style>"));
    }

    #[test]
    fn sanitize_unclosed_img() {
        let out = sanitize_html(r#"<p>a<img src="x.png"><br>b</p>"#);
        assert_eq!(out, r#"<p>a<img src="x.png" /><br />b</p>"#);
    }

    #[test]
    fn rewrites_cid() {
        let html = r#"<img src="cid:ABC.123@x" width=100><img src='cid:xyz'> background="cid:image001.png@01DA""#;
        let out = rewrite_cid(html, "http://mailhub.localhost/cid/7/");
        assert!(out.contains(r#"src="http://mailhub.localhost/cid/7/ABC.123%40x""#));
        assert!(out.contains(r#"src='http://mailhub.localhost/cid/7/xyz'"#));
        assert!(!out.contains("cid:"));
        assert_eq!(rewrite_cid("<p>no cid here</p>", "x"), "<p>no cid here</p>");
    }

    #[test]
    fn snippet_skips_quotes() {
        assert_eq!(snippet("\n  第一行  \n> 引用\n\n第二行", 100), "第一行  第二行");
        assert_eq!(snippet("一二三四五", 4), "一二三…");
    }
}
