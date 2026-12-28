//! 测试用的假 IMAP 服务器：只实现同步引擎用到的命令，每个文件夹各自存邮件、各自记已读标记。

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;

#[derive(Clone)]
pub struct Mail {
    pub uid: u32,
    pub raw: String,
    pub seen: bool,
    /// 模拟 QQ 等服务器对个别邮件返回非法的 `BODYSTRUCTURE (NIL NIL ...)`
    pub bad_structure: bool,
}

#[derive(Default)]
pub struct State {
    /// 收到的命令（去掉标签）
    pub log: Vec<String>,
    /// 文件夹名 → 里面的邮件
    pub folders: Vec<(String, Vec<Mail>)>,
}

impl State {
    fn folder(&self, name: &str) -> Option<usize> {
        self.folders.iter().position(|(n, _)| n.eq_ignore_ascii_case(name))
    }

    fn next_uid(mails: &[Mail]) -> u32 {
        mails.iter().map(|m| m.uid).max().unwrap_or(0) + 1
    }

    fn flags(mail: &Mail) -> String {
        if mail.seen {
            "\\Seen".into()
        } else {
            String::new()
        }
    }
}

pub struct Mock {
    pub port: u16,
    pub state: Arc<Mutex<State>>,
    /// 测试往这里加一，服务器就在 IDLE 里往收件箱投一封新邮件
    pub new_mail: Arc<AtomicUsize>,
}

impl Mock {
    /// 收件箱里放 `subjects` 这些邮件，另外有一个空的"已发送"和一个空的"已删除"
    pub fn start(subjects: &[&str]) -> Arc<Self> {
        Self::start_on("127.0.0.1:0", subjects)
    }

    /// `addr` 传 `"127.0.0.1:0"` 就是随机端口
    pub fn start_on(addr: &str, subjects: &[&str]) -> Arc<Self> {
        let inbox = subjects
            .iter()
            .enumerate()
            .map(|(i, s)| Mail {
                uid: i as u32 + 1,
                raw: raw_mail(i as u32 + 1, s),
                seen: false,
                bad_structure: false,
            })
            .collect();
        let state = Arc::new(Mutex::new(State {
            log: Vec::new(),
            folders: vec![
                ("INBOX".into(), inbox),
                ("Sent".into(), Vec::new()),
                ("Trash".into(), Vec::new()),
            ],
        }));
        let listener = TcpListener::bind(addr).unwrap();
        let port = listener.local_addr().unwrap().port();
        let mock = Arc::new(Mock {
            port,
            state: state.clone(),
            new_mail: Arc::new(AtomicUsize::new(0)),
        });
        let m = mock.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let m = m.clone();
                std::thread::spawn(move || serve(stream, m));
            }
        });
        mock
    }

    pub fn log(&self) -> Vec<String> {
        self.state.lock().unwrap().log.clone()
    }

    pub fn push_new_mail(&self) {
        self.new_mail.fetch_add(1, Ordering::SeqCst);
    }

    pub fn saw(&self, needle: &str) -> bool {
        self.log().iter().any(|c| c.contains(needle))
    }

    /// 某个文件夹里现在的邮件数
    pub fn count(&self, folder: &str) -> usize {
        let st = self.state.lock().unwrap();
        st.folders.iter().find(|(n, _)| n == folder).map(|(_, m)| m.len()).unwrap_or(0)
    }
}

pub fn raw_mail(uid: u32, subject: &str) -> String {
    let b64 = |s: &str| base64::engine::general_purpose::STANDARD.encode(s);
    format!(
        "From: =?UTF-8?B?{}?= <sender{uid}@example.com>\r\n\
         To: me@test.local\r\n\
         Subject: =?UTF-8?B?{}?=\r\n\
         Date: Sat, 26 Dec 2026 10:0{uid}:00 +0800\r\n\
         Message-ID: <m{uid}@example.com>\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         Content-Transfer-Encoding: base64\r\n\
         \r\n\
         {}\r\n",
        b64(&format!("发件人{uid}")),
        b64(subject),
        b64(&format!("这是第 {uid} 封邮件的正文")),
    )
}

fn serve(stream: TcpStream, mock: Arc<Mock>) {
    let read_stream = stream.try_clone().unwrap();
    let mut reader = BufReader::new(read_stream);
    let mut w = stream;
    let mut selected = 0usize;
    let _ = w.write_all(b"* OK Mock IMAP ready\r\n");
    loop {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => return,
            Ok(_) => {}
            Err(_) => return,
        }
        let line = line.trim_end_matches(['\r', '\n']);
        let (tag, cmd) = line.split_once(' ').unwrap_or((line, ""));
        let upper = cmd.to_ascii_uppercase();
        mock.state.lock().unwrap().log.push(cmd.to_string());
        let ok = |w: &mut TcpStream, text: &str| {
            let _ = w.write_all(format!("{tag} OK {text}\r\n").as_bytes());
        };
        let untagged = |w: &mut TcpStream, text: String| {
            let _ = w.write_all(text.as_bytes());
        };
        // "UID XXX <set> ..." 里那个 set
        let set_of = || cmd.split_whitespace().nth(2).unwrap_or("").to_string();

        if upper.starts_with("CAPABILITY") {
            untagged(&mut w, "* CAPABILITY IMAP4rev1 IDLE MOVE UIDPLUS ID\r\n".into());
            ok(&mut w, "CAPABILITY completed");
        } else if upper.starts_with("LOGIN") || upper.starts_with("ID ") || upper.starts_with("NOOP") {
            ok(&mut w, "done");
        } else if upper.starts_with("LIST") {
            untagged(
                &mut w,
                "* LIST (\\HasNoChildren) \"/\" INBOX\r\n\
                 * LIST (\\HasNoChildren \\Sent) \"/\" Sent\r\n\
                 * LIST (\\HasNoChildren) \"/\" Trash\r\n"
                    .into(),
            );
            ok(&mut w, "LIST completed");
        } else if upper.starts_with("SELECT ") || upper.starts_with("EXAMINE ") {
            let name = cmd.split_once(' ').map(|(_, r)| r.trim().trim_matches('"')).unwrap_or("");
            let st = mock.state.lock().unwrap();
            match st.folder(name) {
                Some(i) => {
                    selected = i;
                    let n = st.folders[i].1.len();
                    let next = State::next_uid(&st.folders[i].1);
                    untagged(
                        &mut w,
                        format!(
                            "* {n} EXISTS\r\n* 0 RECENT\r\n* FLAGS (\\Answered \\Flagged \\Deleted \\Seen \\Draft)\r\n\
                             * OK [UIDVALIDITY 1] UIDs valid\r\n* OK [UIDNEXT {next}] next\r\n"
                        ),
                    );
                    ok(&mut w, "[READ-WRITE] SELECT completed");
                }
                None => {
                    let _ = w.write_all(format!("{tag} NO no such mailbox\r\n").as_bytes());
                }
            }
        } else if upper.starts_with("STATUS ") {
            let name = cmd.split_once(' ').map(|(_, r)| r.trim().trim_matches('"')).unwrap_or("");
            let st = mock.state.lock().unwrap();
            match st.folder(name) {
                Some(i) => {
                    let mails = &st.folders[i].1;
                    untagged(
                        &mut w,
                        format!(
                            "* STATUS \"{}\" (MESSAGES {} UNSEEN {} UIDNEXT {} UIDVALIDITY 1)\r\n",
                            st.folders[i].0,
                            mails.len(),
                            mails.iter().filter(|m| !m.seen).count(),
                            State::next_uid(mails)
                        ),
                    );
                    ok(&mut w, "STATUS completed");
                }
                None => {
                    let _ = w.write_all(format!("{tag} NO no such mailbox\r\n").as_bytes());
                }
            }
        } else if upper.starts_with("UID SEARCH") {
            let st = mock.state.lock().unwrap();
            let mails = &st.folders[selected].1;
            let from = cmd
                .split_once("UID ")
                .and_then(|(_, r)| r.split(':').next())
                .and_then(|a| a.parse::<u32>().ok())
                .unwrap_or(1);
            let uids = list(mails.iter().filter(|m| m.uid >= from).map(|m| m.uid));
            untagged(&mut w, format!("* SEARCH {uids}\r\n"));
            ok(&mut w, "SEARCH completed");
        } else if upper.starts_with("UID FETCH") {
            let items = upper.clone();
            let set = set_of();
            let mut resp = String::new();
            {
                let st = mock.state.lock().unwrap();
                let mails = st.folders[selected].1.clone();
                for uid in parse_set(&set, State::next_uid(&mails) - 1) {
                    let Some(mail) = mails.iter().find(|m| m.uid == uid) else {
                        continue;
                    };
                    let flags = State::flags(mail);
                    let raw = &mail.raw;
                    let wants_body = items.contains("BODY[]") || items.contains("BODY.PEEK[]");
                    let wants_bs = items.contains("BODYSTRUCTURE");
                    let wants_headers = items.contains("HEADER.FIELDS");
                    let structure = if mail.bad_structure {
                        "(NIL NIL (\"CHARSET\" \"GB2312\") NIL NIL NIL 0 NIL NIL NIL)".to_string()
                    } else {
                        "(\"TEXT\" \"PLAIN\" (\"CHARSET\" \"UTF-8\") NIL NIL \"BASE64\" 40 1 NIL NIL NIL NIL)".to_string()
                    };
                    resp.push_str(&if wants_body {
                        format!("* {uid} FETCH (UID {uid} FLAGS ({flags}) BODY[] {{{}}}\r\n{})\r\n", raw.len(), raw)
                    } else if wants_bs && wants_headers {
                        let end = raw.find("\r\n\r\n").unwrap_or(raw.len());
                        let header = &raw[..end + 2];
                        format!(
                            "* {uid} FETCH (UID {uid} FLAGS ({flags}) INTERNALDATE \"26-Dec-2026 10:00:00 +0800\" \
                             RFC822.SIZE {} BODYSTRUCTURE {} \
                             BODY[HEADER.FIELDS (DATE FROM SUBJECT)] {{{}}}\r\n{})\r\n",
                            raw.len(),
                            structure,
                            header.len(),
                            header
                        )
                    } else if wants_bs {
                        format!("* {uid} FETCH (UID {uid} BODYSTRUCTURE {structure})\r\n")
                    } else if wants_headers {
                        let end = raw.find("\r\n\r\n").unwrap_or(raw.len());
                        let header = &raw[..end + 2];
                        format!(
                            "* {uid} FETCH (UID {uid} FLAGS ({flags}) INTERNALDATE \"26-Dec-2026 10:00:00 +0800\" \
                             RFC822.SIZE {} BODY[HEADER.FIELDS (DATE FROM SUBJECT)] {{{}}}\r\n{})\r\n",
                            raw.len(),
                            header.len(),
                            header
                        )
                    } else {
                        format!("* {uid} FETCH (UID {uid} FLAGS ({flags}))\r\n")
                    });
                }
            }
            untagged(&mut w, resp);
            ok(&mut w, "FETCH completed");
        } else if upper.starts_with("UID STORE") {
            let set = set_of();
            let mut resp = String::new();
            {
                let mut st = mock.state.lock().unwrap();
                let top = State::next_uid(&st.folders[selected].1) - 1;
                let targets = parse_set(&set, top);
                let mails = &mut st.folders[selected].1;
                for mail in mails.iter_mut().filter(|m| targets.contains(&m.uid)) {
                    if upper.contains("\\SEEN") {
                        mail.seen = upper.contains("+FLAGS");
                    }
                }
                if !upper.contains("SILENT") {
                    for mail in mails.iter().filter(|m| targets.contains(&m.uid)) {
                        resp.push_str(&format!("* {} FETCH (UID {} FLAGS ({}))\r\n", mail.uid, mail.uid, State::flags(mail)));
                    }
                }
            }
            untagged(&mut w, resp);
            ok(&mut w, "STORE completed");
        } else if upper.starts_with("UID MOVE") || upper.starts_with("UID COPY") {
            // UID MOVE <set> <mailbox>
            let set = set_of();
            let target = cmd.split_whitespace().nth(3).unwrap_or("").trim_matches('"').to_string();
            let mut resp = String::new();
            let mut moved = Vec::new();
            let dest = {
                let st = mock.state.lock().unwrap();
                let top = State::next_uid(&st.folders[selected].1) - 1;
                let targets = parse_set(&set, top);
                let Some(dest) = st.folder(&target) else {
                    drop(st);
                    let _ = w.write_all(format!("{tag} NO no such mailbox\r\n").as_bytes());
                    continue;
                };
                let mut next = State::next_uid(&st.folders[dest].1);
                for mail in st.folders[selected].1.iter().filter(|m| targets.contains(&m.uid)) {
                    moved.push((mail.uid, next));
                    next += 1;
                }
                dest
            };
            for (old, new) in &moved {
                let mut st = mock.state.lock().unwrap();
                if let Some(pos) = st.folders[selected].1.iter().position(|m| m.uid == *old) {
                    let mut mail = st.folders[selected].1.remove(pos);
                    if upper.starts_with("UID COPY") {
                        let copy = Mail { uid: *new, raw: mail.raw.clone(), seen: mail.seen, bad_structure: mail.bad_structure };
                        st.folders[dest].1.push(copy);
                    } else {
                        mail.uid = *new;
                        st.folders[dest].1.push(mail);
                        resp.push_str(&format!("* {old} EXPUNGE\r\n"));
                    }
                }
            }
            untagged(&mut w, resp);
            ok(&mut w, "MOVE completed");
        } else if upper.starts_with("APPEND ") {
            // APPEND "Sent" (\Seen) {字节数}，下一行就是邮件原文
            let target = cmd.split_whitespace().nth(1).unwrap_or("INBOX").trim_matches('"').to_string();
            let size = cmd
                .rsplit('{')
                .next()
                .and_then(|s| s.trim_end_matches('}').trim().parse::<usize>().ok())
                .unwrap_or(0);
            let _ = w.write_all(b"+ Ready for literal\r\n");
            let mut raw = vec![0u8; size];
            if reader.read_exact(&mut raw).is_err() {
                return;
            }
            let mut st = mock.state.lock().unwrap();
            match st.folder(&target) {
                Some(i) => {
                    let uid = State::next_uid(&st.folders[i].1);
                    st.folders[i].1.push(Mail {
                        uid,
                        raw: String::from_utf8_lossy(&raw).into_owned(),
                        seen: true,
                        bad_structure: false,
                    });
                    drop(st);
                    ok(&mut w, "[APPENDUID 1 1] APPEND completed");
                }
                None => {
                    let _ = w.write_all(format!("{tag} NO no such mailbox\r\n").as_bytes());
                }
            }
        } else if upper.starts_with("UID EXPUNGE") || upper == "EXPUNGE" {
            let set = if upper == "EXPUNGE" { String::new() } else { set_of() };
            let mut resp = String::new();
            {
                let mut st = mock.state.lock().unwrap();
                let top = State::next_uid(&st.folders[selected].1) - 1;
                let targets = parse_set(&set, top);
                let before = st.folders[selected].1.len();
                st.folders[selected].1.retain(|m| !(targets.contains(&m.uid) || set.is_empty()));
                for _ in st.folders[selected].1.len()..before {
                    resp.push_str("* 1 EXPUNGE\r\n");
                }
            }
            untagged(&mut w, resp);
            ok(&mut w, "EXPUNGE completed");
        } else if upper.starts_with("IDLE") {
            let _ = w.write_all(b"+ idling\r\n");
            let sock = reader.get_ref().try_clone().unwrap();
            let _ = sock.set_read_timeout(Some(Duration::from_millis(50)));
            loop {
                if mock.new_mail.load(Ordering::SeqCst) > 0 {
                    mock.new_mail.fetch_sub(1, Ordering::SeqCst);
                    let n = {
                        let mut st = mock.state.lock().unwrap();
                        let inbox = &mut st.folders[0].1;
                        let uid = State::next_uid(inbox);
                        inbox.push(Mail { uid, raw: raw_mail(uid, "新到的邮件"), seen: false, bad_structure: false });
                        inbox.len()
                    };
                    if selected == 0 {
                        let _ = w.write_all(format!("* {n} EXISTS\r\n").as_bytes());
                    }
                }
                let mut line = String::new();
                match reader.read_line(&mut line) {
                    Ok(0) => return,
                    Ok(_) => {
                        let _ = sock.set_read_timeout(None);
                        ok(&mut w, "IDLE terminated");
                        break;
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(20)),
                }
            }
        } else if upper.starts_with("LOGOUT") {
            untagged(&mut w, "* BYE Mock IMAP logging out\r\n".into());
            ok(&mut w, "LOGOUT completed");
            return;
        } else {
            let _ = w.write_all(format!("{tag} BAD unsupported: {cmd}\r\n").as_bytes());
        }
    }
}

fn list(v: impl Iterator<Item = u32>) -> String {
    v.map(|u| u.to_string()).collect::<Vec<_>>().join(" ")
}

/// "1,2" / "1:2" / "3:*" → uid 列表。`*` 就是 `top`。
pub fn parse_set(set: &str, top: u32) -> Vec<u32> {
    let mut out = Vec::new();
    for part in set.split(',') {
        match part.split_once(':') {
            Some((a, b)) => {
                let from: u32 = a.parse().unwrap_or(1);
                let to = if b == "*" { top } else { b.parse().unwrap_or(from) };
                out.extend(from..=to.max(from));
            }
            None => {
                if let Ok(a) = part.parse::<u32>() {
                    out.push(a);
                }
            }
        }
    }
    out
}
