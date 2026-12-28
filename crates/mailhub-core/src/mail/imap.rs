//! IMAP 客户端封装：登录、ID、列目录、取邮件头/正文、改标记、IDLE。
//!
//! 一个 `ImapConn` 就是一条登录后的连接，由同步线程独占，不跨线程共享。

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::Duration;

use chrono::{DateTime, FixedOffset};
use imap::extensions::idle::WaitOutcome;
use imap::types::{Flag, UnsolicitedResponse};
use imap::Session;
use imap_proto::{BodyContentCommon, BodyContentSinglePart, BodyStructure, ContentEncoding, NameAttribute};
use native_tls::TlsStream;

use super::tls::{self, Conn, COMMAND_TIMEOUT, CONNECT_TIMEOUT};
use super::wake::{WakeFlag, WakeStream};
use crate::error::{Error, Result};
use crate::model::{Account, Security, TlsMode};
use crate::providers;

type Stream = WakeStream<Conn>;

const HEADER_QUERY: &str = "BODY.PEEK[HEADER.FIELDS (DATE FROM SENDER REPLY-TO TO CC BCC SUBJECT \
                            MESSAGE-ID IN-REPLY-TO REFERENCES CONTENT-TYPE IMPORTANCE X-PRIORITY \
                            X-MAILER LIST-ID)]";

/// 一条命令最多带多少个 UID
pub const UID_CHUNK: usize = 100;

pub struct ImapConn {
    session: Session<Stream>,
    wake: WakeFlag,
    pub capabilities: Vec<String>,
    pub idle_supported: bool,
    pub uidplus: bool,
    pub has_move: bool,
    /// 服务器的 BODYSTRUCTURE 是否可信（解析失败过就不再要它）
    pub structure_ok: bool,
    compat_id_sent: bool,
}

#[derive(Debug, Clone)]
pub struct RawFolder {
    pub name: String,
    pub attrs: Vec<String>,
    pub delimiter: String,
}

#[derive(Debug, Clone, Default)]
pub struct Selected {
    pub uid_validity: u32,
    pub uid_next: u32,
    pub exists: u32,
    pub unseen: u32,
}

#[derive(Debug, Clone, Default)]
pub struct MailboxStatus {
    pub exists: u32,
    pub unseen: u32,
    pub uid_next: u32,
    pub uid_validity: u32,
}

#[derive(Debug, Clone)]
pub struct RawHeaders {
    pub uid: u32,
    pub flags: Vec<String>,
    pub internal_date: i64,
    pub size: u32,
    pub header: Vec<u8>,
    pub parts: Vec<PartInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawMessage {
    pub uid: u32,
    pub flags: Vec<String>,
    pub raw: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartKind {
    Text,
    Html,
    Attachment,
    Inline,
    Message,
    Other,
}

#[derive(Debug, Clone)]
pub struct PartInfo {
    /// IMAP 的 part 编号，如 `1`、`2.1`
    pub number: String,
    pub kind: PartKind,
    /// 小写的 `type/subtype`
    pub content_type: String,
    pub filename: Option<String>,
    pub charset: Option<String>,
    pub encoding: String,
    pub size: u32,
    pub content_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdleOutcome {
    Changed,
    TimedOut,
    Unsupported,
}

pub fn connect(account: &Account, password: &str) -> Result<ImapConn> {
    let host = account.imap.host.as_str();
    let wake = WakeFlag::default();
    let tcp = tls::connect_tcp(host, account.imap.port, CONNECT_TIMEOUT)?;

    let (mut client, need_greeting) = match account.imap.security {
        Security::Ssl => {
            let tls = tls::handshake(tcp, host, account.tls_mode)?;
            (
                imap::Client::new(WakeStream::new(Conn::Tls(tls), wake.clone())),
                true,
            )
        }
        Security::None => (
            imap::Client::new(WakeStream::new(Conn::Plain(tcp), wake.clone())),
            true,
        ),
        Security::StartTls => {
            // STARTTLS 的握手自己做（库里登录前的方法不公开），升级完再交给库登录
            let tls = starttls(tcp, host, account.tls_mode)?;
            (
                imap::Client::new(WakeStream::new(Conn::Tls(tls), wake.clone())),
                false,
            )
        }
    };

    if need_greeting {
        let greeting = client.read_greeting().map_err(map_err)?;
        check_greeting(&greeting)?;
    }

    let user = account.imap_user();
    let mut session = client.login(user, password).map_err(|(e, _)| map_err(e))?;
    let caps = session.capabilities().map_err(map_err)?;
    let cap_names: Vec<String> = caps
        .iter()
        .map(|c| match c {
            imap_proto::Capability::Imap4rev1 => "IMAP4rev1".to_string(),
            imap_proto::Capability::Auth(s) => format!("AUTH={s}"),
            imap_proto::Capability::Atom(s) => s.to_string(),
        })
        .collect();
    let has = |s: &str| cap_names.iter().any(|c| c.eq_ignore_ascii_case(s));
    let (idle_supported, uidplus, has_move, has_id) =
        (has("IDLE"), has("UIDPLUS"), has("MOVE"), has("ID"));
    let mut conn = ImapConn {
        session,
        wake,
        capabilities: cap_names,
        idle_supported,
        uidplus,
        has_move,
        structure_ok: true,
        compat_id_sent: false,
    };
    if has_id || providers::must_send_id(&account.provider) {
        conn.send_id(false)?;
    }
    Ok(conn)
}

/// 明文连上后升级为 TLS：读问候 → STARTTLS → 握手
fn starttls(tcp: TcpStream, host: &str, mode: TlsMode) -> Result<TlsStream<TcpStream>> {
    let mut io = BufReader::new(tcp);
    let mut line = String::new();
    io.read_line(&mut line)?;
    check_greeting(line.as_bytes())?;
    io.get_mut().write_all(b"a1 STARTTLS\r\n")?;
    io.get_mut().flush()?;
    loop {
        line.clear();
        if io.read_line(&mut line)? == 0 {
            return Err(Error::network("STARTTLS 时连接中断"));
        }
        if line.starts_with("a1 ") {
            if line.starts_with("a1 OK") {
                break;
            }
            return Err(classify_no(line[3..].trim()));
        }
        // 服务器在 STARTTLS 后不会主动发别的，碰到不认识的行按错误处理
        if !line.starts_with('*') {
            return Err(Error::protocol(format!("STARTTLS 响应无法识别: {}", line.trim())));
        }
    }
    let tcp = io.into_inner();
    tcp.set_read_timeout(Some(COMMAND_TIMEOUT))?;
    tcp.set_write_timeout(Some(tls::WRITE_TIMEOUT))?;
    tls::handshake(tcp, host, mode)
}

fn check_greeting(greeting: &[u8]) -> Result<()> {
    if greeting.starts_with(b"* BYE") {
        return Err(Error::network(format!(
            "服务器拒绝连接: {}",
            String::from_utf8_lossy(&greeting[5..]).trim()
        )));
    }
    Ok(())
}

fn id_command(compat: bool) -> String {
    if compat {
        // 网易对不认识的客户端有时仍拒绝打开信箱，换成常见客户端的标识再试一次
        r#"ID ("name" "Thunderbird" "version" "128.0" "os" "Windows")"#.to_string()
    } else {
        format!(
            r#"ID ("name" "MailHub" "version" "{}" "vendor" "MailHub")"#,
            env!("CARGO_PKG_VERSION")
        )
    }
}

impl ImapConn {
    fn send_id(&mut self, compat: bool) -> Result<()> {
        match self.session.run_command_and_check_ok(id_command(compat)) {
            Ok(()) => Ok(()),
            Err(imap::Error::Bad(_)) => Ok(()),
            Err(e) => Err(map_err(e)),
        }
    }

    /// 网易 "Unsafe Login"：换一个 ID 再试一次
    fn with_unsafe_retry<T>(&mut self, f: impl Fn(&mut Self) -> Result<T>) -> Result<T> {
        match f(self) {
            Err(Error::Auth(msg)) if msg.contains("Unsafe") && !self.compat_id_sent => {
                tracing::warn!(target: "mailhub_core::imap", "服务器返回 Unsafe Login，换 ID 重试");
                self.compat_id_sent = true;
                self.send_id(true)?;
                f(self)
            }
            other => other,
        }
    }

    pub fn wake(&self) {
        self.wake.set();
    }

    /// 给外部用的唤醒开关：别的线程持有它就能把 IDLE 叫醒
    pub fn wake_flag(&self) -> WakeFlag {
        self.wake.clone()
    }

    pub fn noop(&mut self) -> Result<()> {
        self.session.noop().map_err(map_err)
    }

    pub fn logout(&mut self) {
        let _ = self.session.logout();
    }

    fn raw_folders(&mut self, pattern: &str) -> Result<Vec<RawFolder>> {
        let names = self.session.list(Some(""), Some(pattern)).map_err(map_err)?;
        Ok(names
            .iter()
            .map(|n| RawFolder {
                name: n.name().to_string(),
                attrs: n.attributes().iter().map(attr_str).collect(),
                delimiter: n.delimiter().unwrap_or("/").to_string(),
            })
            .collect())
    }

    pub fn list_folders(&mut self) -> Result<Vec<RawFolder>> {
        let out = self.raw_folders("*")?;
        // 有的服务器对 "*" 不返回任何东西，换成 "%" 再问一次
        if out.is_empty() {
            return self.raw_folders("%");
        }
        Ok(out)
    }

    pub fn select(&mut self, name: &str) -> Result<Selected> {
        let mb = self.with_unsafe_retry(|s| s.session.select(name).map_err(map_err))?;
        Ok(Selected {
            uid_validity: mb.uid_validity.unwrap_or(0),
            uid_next: mb.uid_next.unwrap_or(0),
            exists: mb.exists,
            unseen: mb.unseen.unwrap_or(0),
        })
    }

    pub fn status(&mut self, name: &str) -> Result<MailboxStatus> {
        let items = "(MESSAGES UNSEEN UIDNEXT UIDVALIDITY)";
        let mb = self.with_unsafe_retry(|s| s.session.status(name, items).map_err(map_err))?;
        Ok(MailboxStatus {
            exists: mb.exists,
            unseen: mb.unseen.unwrap_or(0),
            uid_next: mb.uid_next.unwrap_or(0),
            uid_validity: mb.uid_validity.unwrap_or(0),
        })
    }

    /// 返回升序的 UID 列表。criteria 例如 `UID 100:*`、`SINCE 1-Jan-2026`、`ALL`
    pub fn uid_search(&mut self, criteria: &str) -> Result<Vec<u32>> {
        let set: HashSet<u32> = self.session.uid_search(criteria).map_err(map_err)?;
        let mut v: Vec<u32> = set.into_iter().collect();
        v.sort_unstable();
        Ok(v)
    }

    /// 只取邮件头。BODYSTRUCTURE 不放在同一条 FETCH 里：个别邮件（QQ 上见过
    /// `BODYSTRUCTURE (NIL NIL ...)`）结构不合法，会让整条响应解析失败、连接作废。
    pub fn fetch_headers(&mut self, uids: &[u32]) -> Result<Vec<RawHeaders>> {
        let mut out = Vec::with_capacity(uids.len());
        for chunk in uids.chunks(UID_CHUNK) {
            let set = uid_set(chunk);
            let query = format!("(UID FLAGS INTERNALDATE RFC822.SIZE {HEADER_QUERY})");
            let fetches = self.session.uid_fetch(&set, query.as_str()).map_err(map_err)?;
            for f in fetches.iter() {
                let Some(uid) = f.uid else { continue };
                out.push(RawHeaders {
                    uid,
                    flags: flag_strings(f.flags()),
                    internal_date: f
                        .internal_date()
                        .map(|d| d.timestamp())
                        .unwrap_or(crate::db::now()),
                    size: f.size.unwrap_or(0),
                    header: f.header().unwrap_or(&[]).to_vec(),
                    parts: Vec::new(),
                });
            }
        }
        Ok(out)
    }

    /// 只取 BODYSTRUCTURE（大邮件用来避开附件）。按需单独请求，坏结构不会拖垮整批邮件头。
    pub fn fetch_structures(&mut self, uids: &[u32]) -> Result<Vec<(u32, Vec<PartInfo>)>> {
        let mut out = Vec::new();
        for chunk in uids.chunks(UID_CHUNK) {
            let fetches = self
                .session
                .uid_fetch(uid_set(chunk), "(UID BODYSTRUCTURE)")
                .map_err(map_err)?;
            for f in fetches.iter() {
                if let (Some(uid), Some(bs)) = (f.uid, f.bodystructure()) {
                    out.push((uid, parts_from_structure(bs)));
                }
            }
        }
        Ok(out)
    }

    pub fn fetch_flags(&mut self, uids: &[u32]) -> Result<Vec<(u32, Vec<String>)>> {
        let mut out = Vec::with_capacity(uids.len());
        for chunk in uids.chunks(UID_CHUNK) {
            let fetches = self
                .session
                .uid_fetch(uid_set(chunk), "(UID FLAGS)")
                .map_err(map_err)?;
            for f in fetches.iter() {
                if let Some(uid) = f.uid {
                    out.push((uid, flag_strings(f.flags())));
                }
            }
        }
        Ok(out)
    }

    /// 整封下载（RFC822）。一次带多个 UID，减少往返。
    pub fn fetch_full(&mut self, uids: &[u32]) -> Result<Vec<RawMessage>> {
        let mut out = Vec::with_capacity(uids.len());
        for chunk in uids.chunks(10) {
            let fetches = self
                .session
                .uid_fetch(uid_set(chunk), "(UID FLAGS BODY.PEEK[])")
                .map_err(map_err)?;
            for f in fetches.iter() {
                if let (Some(uid), Some(raw)) = (f.uid, f.body()) {
                    out.push(RawMessage {
                        uid,
                        flags: flag_strings(f.flags()),
                        raw: raw.to_vec(),
                    });
                }
            }
        }
        Ok(out)
    }

    /// 只下载指定的 MIME 部分（大邮件不带附件）
    pub fn fetch_parts(&mut self, uid: u32, numbers: &[String]) -> Result<Vec<(String, Vec<u8>)>> {
        let mut query = String::from("(UID");
        for n in numbers {
            query.push_str(&format!(" BODY.PEEK[{n}]"));
        }
        query.push(')');
        let fetches = self
            .session
            .uid_fetch(uid.to_string(), query.as_str())
            .map_err(map_err)?;
        let mut out = Vec::new();
        if let Some(f) = fetches.get(0) {
            for n in numbers {
                let path: Vec<u32> = n.split('.').filter_map(|s| s.parse().ok()).collect();
                if let Some(bytes) = f.section(&imap_proto::SectionPath::Part(path, None)) {
                    out.push((n.clone(), bytes.to_vec()));
                }
            }
        }
        Ok(out)
    }

    /// query 例如 `+FLAGS (\\Seen)`、`-FLAGS (\\Seen)`、`+FLAGS (\\Flagged)`
    pub fn uid_store(&mut self, uids: &[u32], query: &str) -> Result<()> {
        for chunk in uids.chunks(UID_CHUNK) {
            self.session
                .uid_store(uid_set(chunk), query)
                .map_err(map_err)?;
        }
        Ok(())
    }

    /// 移动到另一个文件夹（服务器支持 MOVE 就用 MOVE，否则 COPY + 删除）
    pub fn uid_move(&mut self, uids: &[u32], to: &str) -> Result<()> {
        let mut last_err = None;
        for chunk in uids.chunks(UID_CHUNK) {
            let set = uid_set(chunk);
            let r = if self.has_move {
                self.session.uid_mv(&set, to).map_err(map_err)
            } else {
                self.session
                    .uid_copy(&set, quote_mailbox(to))
                    .map_err(map_err)
                    .and_then(|_| {
                        self.session
                            .uid_store(&set, "+FLAGS.SILENT (\\Deleted)")
                            .map_err(map_err)
                    })
                    .and_then(|_| self.expunge_uids(&set))
            };
            if let Err(e) = r {
                last_err = Some(e);
            }
        }
        last_err.map_or(Ok(()), Err)
    }

    /// 彻底删除
    pub fn uid_delete(&mut self, uids: &[u32]) -> Result<()> {
        self.uid_store(uids, "+FLAGS.SILENT (\\Deleted)")?;
        self.expunge_uids(&uid_set(uids))
    }

    fn expunge_uids(&mut self, set: &str) -> Result<()> {
        if self.uidplus {
            self.session.uid_expunge(set).map_err(map_err)?;
        } else {
            self.session.expunge().map_err(map_err)?;
        }
        Ok(())
    }

    pub fn append(
        &mut self,
        folder: &str,
        flags: &[&str],
        date: Option<DateTime<FixedOffset>>,
        raw: &[u8],
    ) -> Result<()> {
        let mut cmd = self.session.append(folder, raw);
        let parsed: Vec<Flag<'_>> = flags.iter().map(|f| parse_flag(f)).collect();
        if !parsed.is_empty() {
            cmd.flags(parsed);
        }
        if let Some(d) = date {
            cmd.internal_date(d);
        }
        cmd.finish().map_err(map_err)?;
        Ok(())
    }

    /// 在当前选中的文件夹上等待变化。有命令要处理时（另一个线程调用 `wake`）立即返回 TimedOut。
    pub fn idle_wait(&mut self, timeout: Duration) -> Result<IdleOutcome> {
        if !self.idle_supported {
            return Ok(IdleOutcome::Unsupported);
        }
        let session = &mut self.session;
        let result = catch_unwind(AssertUnwindSafe(|| {
            session
                .idle()
                .keepalive(false)
                .timeout(timeout)
                .wait_while(|resp| {
                    !matches!(
                        resp,
                        UnsolicitedResponse::Exists(_)
                            | UnsolicitedResponse::Expunge(_)
                            | UnsolicitedResponse::Recent(_)
                            | UnsolicitedResponse::Fetch { .. }
                    )
                })
        }));
        match result {
            Ok(Ok(WaitOutcome::MailboxChanged)) => Ok(IdleOutcome::Changed),
            Ok(Ok(WaitOutcome::TimedOut)) => Ok(IdleOutcome::TimedOut),
            Ok(Err(e)) => Err(map_err(e)),
            Err(_) => {
                // 库内部 panic 了，连接状态不可信：交给上层重连并改用轮询
                Err(Error::network("IDLE 异常结束，改用轮询"))
            }
        }
    }
}

fn attr_str(a: &NameAttribute) -> String {
    let s: &str = match a {
        NameAttribute::NoInferiors => "\\Noinferiors",
        NameAttribute::NoSelect => "\\Noselect",
        NameAttribute::Marked => "\\Marked",
        NameAttribute::Unmarked => "\\Unmarked",
        NameAttribute::All => "\\All",
        NameAttribute::Archive => "\\Archive",
        NameAttribute::Drafts => "\\Drafts",
        NameAttribute::Flagged => "\\Flagged",
        NameAttribute::Junk => "\\Junk",
        NameAttribute::Sent => "\\Sent",
        NameAttribute::Trash => "\\Trash",
        NameAttribute::Extension(s) => s,
        _ => "",
    };
    s.to_string()
}

/// `\Seen` 这样的字符串 → 库的 Flag
fn parse_flag(s: &str) -> Flag<'static> {
    match s.trim_matches('\\') {
        "Seen" => Flag::Seen,
        "Answered" => Flag::Answered,
        "Flagged" => Flag::Flagged,
        "Deleted" => Flag::Deleted,
        "Draft" => Flag::Draft,
        "Recent" => Flag::Recent,
        other => Flag::Custom(std::borrow::Cow::Owned(other.to_string())),
    }
    .into_owned()
}

fn flag_strings(flags: &[Flag<'_>]) -> Vec<String> {
    flags
        .iter()
        .filter_map(|f| match f {
            Flag::Seen => Some("\\Seen"),
            Flag::Answered => Some("\\Answered"),
            Flag::Flagged => Some("\\Flagged"),
            Flag::Deleted => Some("\\Deleted"),
            Flag::Draft => Some("\\Draft"),
            Flag::Recent => Some("\\Recent"),
            Flag::MayCreate => Some("\\*"),
            Flag::Custom(s) => Some(s.as_ref()),
            _ => None,
        })
        .map(String::from)
        .collect()
}

pub fn has_flag(flags: &[String], name: &str) -> bool {
    flags.iter().any(|f| f.eq_ignore_ascii_case(name))
}

/// 把 UID 列表压成 `1:5,7,9:12` 这种写法
pub fn uid_set(uids: &[u32]) -> String {
    let mut s = String::new();
    let mut i = 0;
    while i < uids.len() {
        let mut j = i;
        while j + 1 < uids.len() && uids[j + 1] == uids[j] + 1 {
            j += 1;
        }
        if !s.is_empty() {
            s.push(',');
        }
        if j > i {
            s.push_str(&format!("{}:{}", uids[i], uids[j]));
        } else {
            s.push_str(&uids[i].to_string());
        }
        i = j + 1;
    }
    s
}

/// 库里 select/status/mv 会自己加引号，copy/append 不会，这里统一处理
pub fn quote_mailbox(name: &str) -> String {
    format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""))
}

/// `SINCE 1-Jan-2026` 这种日期写法
pub fn search_date(date: chrono::NaiveDate) -> String {
    date.format("%d-%b-%Y").to_string()
}

// ---------- BODYSTRUCTURE -> 部件列表 ----------

pub fn parts_from_structure(bs: &BodyStructure) -> Vec<PartInfo> {
    let mut out = Vec::new();
    walk(bs, "", None, &mut out);
    out
}

fn walk(bs: &BodyStructure, prefix: &str, number: Option<&str>, out: &mut Vec<PartInfo>) {
    match bs {
        BodyStructure::Multipart { bodies, .. } => {
            for (i, b) in bodies.iter().enumerate() {
                let n = if prefix.is_empty() {
                    (i + 1).to_string()
                } else {
                    format!("{prefix}.{}", i + 1)
                };
                match b {
                    BodyStructure::Multipart { .. } | BodyStructure::Message { .. } => {
                        walk(b, &n, Some(&n), out)
                    }
                    single => out.push(part_info(single, &n)),
                }
            }
        }
        BodyStructure::Message { body, .. } => {
            let n = number.unwrap_or("1").to_string();
            out.push(PartInfo {
                number: n.clone(),
                kind: PartKind::Message,
                content_type: "message/rfc822".into(),
                filename: None,
                charset: None,
                encoding: String::new(),
                size: 0,
                content_id: None,
            });
            match &**body {
                BodyStructure::Multipart { .. } => walk(body, &n, None, out),
                single => {
                    let inner = format!("{n}.1");
                    out.push(part_info(single, &inner));
                }
            }
        }
        single => out.push(part_info(single, number.unwrap_or("1"))),
    }
}

fn param<'a>(params: &'a [(std::borrow::Cow<'a, str>, std::borrow::Cow<'a, str>)], name: &str) -> Option<String> {
    params
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.to_string())
}

fn part_info(bs: &BodyStructure, number: &str) -> PartInfo {
    let (common, other): (&BodyContentCommon, &BodyContentSinglePart) = match bs {
        BodyStructure::Basic { common, other, .. } | BodyStructure::Text { common, other, .. } => {
            (common, other)
        }
        _ => unreachable!("part_info 只处理单部件"),
    };
    let ctype = format!(
        "{}/{}",
        common.ty.ty.to_ascii_lowercase(),
        common.ty.subtype.to_ascii_lowercase()
    );
    let charset = common.ty.params.as_deref().and_then(|p| param(p, "charset"));
    let filename = common
        .disposition
        .as_ref()
        .and_then(|d| d.params.as_deref().and_then(|p| param(p, "filename")))
        .or_else(|| common.ty.params.as_deref().and_then(|p| param(p, "name")));
    let disposition_inline = common
        .disposition
        .as_ref()
        .map(|d| d.ty.eq_ignore_ascii_case("inline"))
        .unwrap_or(false);
    let disposition_attachment = common
        .disposition
        .as_ref()
        .map(|d| d.ty.eq_ignore_ascii_case("attachment"))
        .unwrap_or(false);
    let has_id = other.id.as_deref().map(|s| !s.is_empty()).unwrap_or(false);
    let kind = if ctype == "text/plain" {
        PartKind::Text
    } else if ctype == "text/html" {
        PartKind::Html
    } else if disposition_attachment {
        PartKind::Attachment
    } else if disposition_inline || (has_id && ctype.starts_with("image/")) {
        PartKind::Inline
    } else if ctype.starts_with("text/") || ctype.starts_with("multipart/") {
        PartKind::Other
    } else {
        PartKind::Attachment
    };
    PartInfo {
        number: number.to_string(),
        kind,
        content_type: ctype,
        filename,
        charset,
        encoding: encoding_str(&other.transfer_encoding).to_string(),
        size: other.octets,
        content_id: other.id.as_deref().map(|s| s.to_string()),
    }
}

fn encoding_str(e: &ContentEncoding) -> &'static str {
    match e {
        ContentEncoding::SevenBit => "7bit",
        ContentEncoding::EightBit => "8bit",
        ContentEncoding::Binary => "binary",
        ContentEncoding::Base64 => "base64",
        ContentEncoding::QuotedPrintable => "quoted-printable",
        ContentEncoding::Other(_) => "base64",
    }
}

// ---------- 错误翻译 ----------

pub fn map_err(e: imap::Error) -> Error {
    match e {
        imap::Error::No(n) => classify_no(&n.information),
        imap::Error::Bad(b) => Error::protocol(format!("服务器拒绝命令: {}", b.information)),
        imap::Error::Io(io) => {
            let kind = io.kind();
            Error::network(format!("网络错误: {io} ({kind:?})"))
        }
        imap::Error::ConnectionLost => Error::network("连接已断开"),
        imap::Error::Tls(e) => Error::cert(format!("TLS 错误: {e}")),
        imap::Error::TlsHandshake(h) => Error::cert(format!("TLS 握手失败: {h}")),
        // imap 库遇到无法解析的未标记响应（例如非法的 BODYSTRUCTURE）会伪装成
        // 不带说明的 BYE；真正的 * BYE 会继续读到连接关闭，报的是 ConnectionLost。
        imap::Error::Bye(b) if b.code.is_none() && b.information == "no explanation given" => {
            Error::protocol("无法解析服务器响应: 服务器返回了无法识别的邮件数据")
        }
        imap::Error::Bye(b) => Error::network(format!("服务器断开连接: {}", b.information)),
        imap::Error::Parse(p) => Error::protocol(format!("无法解析服务器响应: {p}")),
        other => Error::protocol(other.to_string()),
    }
}

/// 服务器回 NO 时的文案分类：授权码错误 / 频率限制 / 网易 Unsafe Login / 其它
fn classify_no(info: &str) -> Error {
    let lower = info.to_ascii_lowercase();
    if lower.contains("unsafe login") {
        return Error::auth(
            "网易拒绝打开信箱（Unsafe Login）。请到网页版确认已开启 IMAP 服务并使用授权码登录",
        );
    }
    let auth_like = lower.contains("login error")
        || lower.contains("password")
        || lower.contains("auth")
        || lower.contains("invalid credentials")
        || lower.contains("授权")
        || lower.contains("用户名或密码")
        || lower.contains("登录");
    let limited = lower.contains("too many")
        || lower.contains("frequen")
        || lower.contains("throttl")
        || lower.contains("rate")
        || lower.contains("频繁")
        || lower.contains("太多");
    if auth_like && limited {
        return Error::RateLimited(format!("登录过于频繁: {info}"));
    }
    if auth_like {
        return Error::Auth(format!("登录被拒绝: {info}"));
    }
    if limited {
        return Error::RateLimited(format!("服务器限制了请求频率: {info}"));
    }
    if lower.contains("not connected") || lower.contains("connection") || lower.contains("连接") {
        return Error::network(format!("连接问题: {info}"));
    }
    Error::protocol(format!("服务器返回: {info}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorKind;

    #[test]
    fn uid_set_compresses_ranges() {
        assert_eq!(uid_set(&[1, 2, 3, 5, 7, 8]), "1:3,5,7:8");
        assert_eq!(uid_set(&[10]), "10");
        assert_eq!(uid_set(&[]), "");
        assert_eq!(uid_set(&[4, 6]), "4,6");
    }

    #[test]
    fn mailbox_quoting() {
        assert_eq!(quote_mailbox("&XfJT0ZAB-"), "\"&XfJT0ZAB-\"");
        assert_eq!(quote_mailbox("a\"b"), "\"a\\\"b\"");
    }

    #[test]
    fn classifies_server_no_responses() {
        assert_eq!(classify_no("LOGIN Login error: 535 Error: authentication failed").kind(), ErrorKind::Auth);
        assert!(classify_no("SELECT Unsafe Login. Please contact kefu@188.com").to_string().contains("Unsafe"));
        assert_eq!(classify_no("too many connections").kind(), ErrorKind::RateLimited);
        assert_eq!(classify_no("Mailbox does not exist").kind(), ErrorKind::Protocol);
    }
}

