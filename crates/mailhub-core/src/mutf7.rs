//! IMAP 的 Modified UTF-7（RFC 3501 §5.1.3）。中文文件夹在服务器上是这种编码，
//! 例如 163 的"已发送"实际叫 `&XfJT0ZAB-`。

use base64::engine::general_purpose::STANDARD_NO_PAD;
use base64::Engine as _;

/// `&XfJT0ZAB-` → `已发送`
pub fn decode(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 1..];
        match after.find('-') {
            Some(0) => {
                out.push('&');
                rest = &after[1..];
            }
            Some(end) => {
                let seg = &after[..end];
                if let Some(text) = decode_segment(seg) {
                    out.push_str(&text);
                } else {
                    // 不是合法的 mUTF-7，按原文保留，别把用户的文件夹名弄丢
                    out.push('&');
                    out.push_str(seg);
                    out.push('-');
                }
                rest = &after[end + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn decode_segment(seg: &str) -> Option<String> {
    let trimmed = seg.trim_end_matches('=');
    let fixed: String = trimmed
        .chars()
        .map(|c| if c == ',' { '/' } else { c })
        .collect();
    let raw = STANDARD_NO_PAD.decode(fixed.as_bytes()).ok()?;
    if raw.len() % 2 != 0 {
        return None;
    }
    let units: Vec<u16> = raw
        .chunks_exact(2)
        .map(|c| u16::from_be_bytes([c[0], c[1]]))
        .collect();
    Some(String::from_utf16_lossy(&units))
}

/// `已发送` → `&XfJT0ZAB-`
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut buf: Vec<u16> = Vec::new();
    for ch in s.chars() {
        if ch == '&' {
            flush(&mut buf, &mut out);
            out.push_str("&-");
        } else if ('\x20'..='\x7e').contains(&ch) {
            flush(&mut buf, &mut out);
            out.push(ch);
        } else {
            let mut tmp = [0u16; 2];
            buf.extend_from_slice(ch.encode_utf16(&mut tmp));
        }
    }
    flush(&mut buf, &mut out);
    out
}

fn flush(buf: &mut Vec<u16>, out: &mut String) {
    if buf.is_empty() {
        return;
    }
    let bytes: Vec<u8> = buf.iter().flat_map(|u| u.to_be_bytes()).collect();
    let b64 = STANDARD_NO_PAD.encode(bytes).replace('/', ",");
    out.push('&');
    out.push_str(&b64);
    out.push('-');
    buf.clear();
}

/// IMAP 文件夹名常带前缀（如 `INBOX/Sent`、`&UXZO1mWHTvZZOQ-`），用于展示时只取最后一段。
pub fn leaf(display_name: &str, delimiter: &str) -> String {
    match display_name.rsplit_once(delimiter) {
        Some((_, last)) if !last.is_empty() => last.to_string(),
        _ => display_name.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_netease_folders() {
        assert_eq!(decode("&XfJT0ZAB-"), "已发送");
        assert_eq!(decode("INBOX"), "INBOX");
        assert_eq!(decode("Has &- amp"), "Has & amp");
        assert_eq!(decode("&UXZO1mWHTvZZOQ-"), "其他文件夹");
    }

    #[test]
    fn encodes_roundtrip() {
        for name in ["已发送", "草稿箱", "INBOX", "A&B", "垃圾邮件", "日本語フォルダー", "😀emoji"] {
            let enc = encode(name);
            assert!(enc.is_ascii(), "{name} -> {enc}");
            assert_eq!(decode(&enc), name);
        }
        assert_eq!(encode("已发送"), "&XfJT0ZAB-");
    }

    #[test]
    fn keeps_garbage_as_is() {
        assert_eq!(decode("&not-base64-"), "&not-base64-");
        assert_eq!(decode("&"), "&");
        assert_eq!(decode("trailing&abc"), "trailing&abc");
    }

    #[test]
    fn leaf_name() {
        assert_eq!(leaf("INBOX/Sent", "/"), "Sent");
        assert_eq!(leaf("Sent", "/"), "Sent");
    }
}
