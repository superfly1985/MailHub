use rusqlite::types::ToSql;
use rusqlite::{params, params_from_iter, OptionalExtension, Row};

use crate::address::{self, Addr};
use crate::db::Store;
use crate::error::*;
use crate::model::*;
use crate::search::{parse_query, ParsedQuery};
use crate::text;

#[derive(Debug, Clone, Default)]
pub struct NewAttachment {
    pub idx: i32,
    pub filename: String,
    pub content_type: String,
    pub size: i64,
    pub content_id: Option<String>,
    pub inline: bool,
}

/// 同步线程解析完一封邮件后交给存储层的内容。
#[derive(Debug, Clone, Default)]
pub struct NewMessage {
    pub account_id: String,
    pub folder_id: i64,
    pub uid: Option<u32>,
    pub message_id: Option<String>,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    pub subject: String,
    pub from: Addr,
    pub to: Vec<Addr>,
    pub cc: Vec<Addr>,
    pub bcc: Vec<Addr>,
    pub reply_to: Vec<Addr>,
    pub date: i64,
    pub internal_date: i64,
    pub size: i64,
    pub unread: bool,
    pub starred: bool,
    pub answered: bool,
    pub forwarded: bool,
    pub draft: bool,
    pub has_attachments: bool,
    pub attachment_count: i32,
    pub snippet: String,
    pub body_text: String,
    pub body_html: String,
    pub headers: serde_json::Value,
    /// 原始邮件缓存路径（相对数据目录的表示），None 表示没缓存
    pub eml_path: Option<String>,
    pub downloaded: bool,
    pub attachments: Vec<NewAttachment>,
}

const SUMMARY_COLS: &str = "m.id, m.uid, m.account_id, m.folder_id, m.message_id, m.subject, \
    m.from_name, m.from_email, m.to_addrs, m.cc_addrs, m.date, m.size, m.unread, m.starred, \
    m.draft, m.answered, m.forwarded, m.has_attachments, m.attachment_count, m.snippet, \
    m.downloaded, a.email, a.label, \
    CASE WHEN f.role = 'sent' THEN rc.grp WHEN sa.id IS NULL THEN c.grp END, \
    f.display_name, f.role, sa.id IS NOT NULL";

fn summary_row(r: &Row) -> rusqlite::Result<MessageSummary> {
    let to: String = r.get(8)?;
    let cc: String = r.get(9)?;
    Ok(MessageSummary {
        id: r.get(0)?,
        uid: r.get(1)?,
        account_id: r.get(2)?,
        folder_id: r.get(3)?,
        message_id: r.get(4)?,
        subject: r.get(5)?,
        from_name: r.get(6)?,
        from_email: r.get(7)?,
        to: address::from_json(&to),
        cc: address::from_json(&cc),
        date: Some(r.get(10)?),
        size: r.get(11)?,
        unread: r.get(12)?,
        starred: r.get(13)?,
        draft: r.get(14)?,
        answered: r.get(15)?,
        forwarded: r.get(16)?,
        has_attachments: r.get(17)?,
        attachment_count: r.get(18)?,
        snippet: r.get(19)?,
        downloaded: r.get(20)?,
        account_email: r.get(21)?,
        account_label: r.get(22)?,
        sender_tag: r.get(23)?,
        folder_name: r.get(24)?,
        folder_role: Some(FolderRole::parse(&r.get::<_, String>(25)?)),
        sender_is_self: r.get(26)?,
    })
}

fn attachment_row(r: &Row) -> rusqlite::Result<Attachment> {
    Ok(Attachment {
        id: r.get(0)?,
        message_id: r.get(1)?,
        idx: r.get(2)?,
        filename: r.get(3)?,
        content_type: r.get(4)?,
        size: r.get(5)?,
        content_id: r.get(6)?,
        inline: r.get(7)?,
    })
}

const ATT_COLS: &str = "id, message_id, idx, filename, content_type, size, content_id, inline";

/// 去掉 Message-ID 外面的尖括号和空白。
pub fn normalize_msg_id(s: &str) -> Option<String> {
    let t = s.trim().trim_start_matches('<').trim_end_matches('>').trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

fn like(v: &str) -> Box<dyn ToSql> {
    Box::new(format!("%{}%", v.trim()))
}

fn build_where(f: &MsgFilter, p: &ParsedQuery) -> (String, Vec<Box<dyn ToSql>>) {
    let mut wh: Vec<String> = Vec::new();
    let mut params: Vec<Box<dyn ToSql>> = Vec::new();
    if let Some(fid) = f.folder_id {
        wh.push("m.folder_id = ?".into());
        params.push(Box::new(fid));
    } else if let Some(role) = f.role {
        wh.push(format!("f.role = '{}'", role.as_str()));
    }
    if let Some(lfid) = f.local_folder_id {
        wh.push(
            "EXISTS (SELECT 1 FROM message_local_folders mlf \
             WHERE mlf.message_id = m.id AND mlf.folder_id = ?)"
                .into(),
        );
        params.push(Box::new(lfid));
    }
    if let Some(acc) = f
        .account_id
        .as_deref()
        .filter(|a| !a.is_empty() && *a != "all")
    {
        wh.push("m.account_id = ?".into());
        params.push(Box::new(acc.to_string()));
    }
    if f.unread_only || p.unread == Some(true) {
        wh.push("m.unread = 1".into());
    } else if p.unread == Some(false) {
        wh.push("m.unread = 0".into());
    }
    if f.starred_only || p.starred == Some(true) {
        wh.push("m.starred = 1".into());
    } else if p.starred == Some(false) {
        wh.push("m.starred = 0".into());
    }
    if f.attachments_only || p.attachments == Some(true) {
        wh.push("m.has_attachments = 1".into());
    }
    for v in &p.from {
        wh.push("(m.from_name LIKE ? OR m.from_email LIKE ?)".into());
        params.push(like(v));
        params.push(like(v));
    }
    for v in &p.to {
        wh.push("m.recipients LIKE ?".into());
        params.push(like(v));
    }
    for v in &p.subject {
        wh.push("m.subject LIKE ?".into());
        params.push(like(v));
    }
    for v in &p.account {
        wh.push("a.email LIKE ?".into());
        params.push(like(v));
    }
    for v in &p.folder {
        wh.push("f.display_name LIKE ?".into());
        params.push(like(v));
    }
    if let Some(t) = p.after {
        wh.push("m.date >= ?".into());
        params.push(Box::new(t));
    }
    if let Some(t) = p.before {
        wh.push("m.date < ?".into());
        params.push(Box::new(t));
    }
    if let Some(e) = &p.text {
        wh.push("m.id IN (SELECT rowid FROM messages_fts WHERE messages_fts MATCH ?)".into());
        params.push(Box::new(e.clone()));
    }
    let sql = if wh.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", wh.join(" AND "))
    };
    (sql, params)
}

impl Store {
    /// 插入或更新一封邮件的头信息。返回 (本地 id, 是否新邮件)。
    /// 同一文件夹里已有相同 Message-ID 但还没 uid 的记录（本地留档的已发送）会被认领。
    pub fn upsert_message(&self, m: &NewMessage) -> Result<(i64, bool)> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let now = super::now();

        if let Some(uid) = m.uid {
            let existing: Option<i64> = tx
                .query_row(
                    "SELECT id FROM messages WHERE folder_id = ?1 AND uid = ?2",
                    params![m.folder_id, uid],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(id) = existing {
                tx.execute(
                    "UPDATE messages SET unread = ?2, starred = ?3, answered = ?4, forwarded = ?5 \
                     WHERE id = ?1",
                    params![id, m.unread, m.starred, m.answered, m.forwarded],
                )?;
                tx.commit()?;
                return Ok((id, false));
            }
        }

        if m.uid.is_some() {
            // 没 uid 的本地记录 = 本地留档的已发送，或离线时先挪过来的邮件。
            // 有 Message-ID 按它认领；没有的按主题+发件人+时间认领。
            let local: Option<i64> = if let Some(mid) = m.message_id.as_deref().filter(|s| !s.is_empty()) {
                tx.query_row(
                    "SELECT id FROM messages WHERE folder_id = ?1 AND uid IS NULL \
                     AND message_id = ?2 LIMIT 1",
                    params![m.folder_id, mid],
                    |r| r.get(0),
                )
                .optional()?
            } else {
                tx.query_row(
                    "SELECT id FROM messages WHERE folder_id = ?1 AND uid IS NULL \
                     AND (message_id IS NULL OR message_id = '') AND subject = ?2 \
                     AND from_email = ?3 AND date = ?4 LIMIT 1",
                    params![m.folder_id, m.subject, m.from.email, m.date],
                    |r| r.get(0),
                )
                .optional()?
            };
            if let Some(id) = local {
                tx.execute(
                    "UPDATE messages SET uid = ?2, date = ?3, internal_date = ?4, size = ?5, \
                     message_id = ?6 WHERE id = ?1",
                    params![id, m.uid, m.date, m.internal_date, m.size, m.message_id],
                )?;
                if let Some(mid) = m.message_id.as_deref().and_then(normalize_msg_id) {
                    crate::db::sync::apply_pending_links(&tx, &m.account_id, &mid, id)?;
                }
                tx.commit()?;
                return Ok((id, false));
            }
        }

        tx.execute(
            "INSERT INTO messages(account_id, folder_id, uid, message_id, in_reply_to, refs, \
               subject, from_name, from_email, to_addrs, cc_addrs, bcc_addrs, reply_to_addrs, \
               recipients, date, internal_date, size, unread, starred, draft, answered, forwarded, \
               has_attachments, attachment_count, snippet, body_text, body_html, eml_path, \
               downloaded, headers, added_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, \
               ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31)",
            params![
                m.account_id,
                m.folder_id,
                m.uid,
                m.message_id,
                m.in_reply_to,
                m.references.join(" "),
                m.subject,
                m.from.name,
                m.from.email,
                address::to_json(&m.to),
                address::to_json(&m.cc),
                address::to_json(&m.bcc),
                address::to_json(&m.reply_to),
                recipients_text(m),
                m.date,
                m.internal_date,
                m.size,
                m.unread,
                m.starred,
                m.draft,
                m.answered,
                m.forwarded,
                m.has_attachments,
                m.attachment_count,
                m.snippet,
                m.body_text,
                m.body_html,
                m.eml_path,
                m.downloaded,
                m.headers.to_string(),
                now,
            ],
        )?;
        let id = tx.last_insert_rowid();
        insert_attachments(&tx, id, &m.attachments)?;
        if let Some(mid) = m.message_id.as_deref().and_then(normalize_msg_id) {
            crate::db::sync::apply_pending_links(&tx, &m.account_id, &mid, id)?;
        }
        tx.commit()?;
        Ok((id, true))
    }

    /// 正文下载完成后补齐内容。
    #[allow(clippy::too_many_arguments)]
    pub fn set_body(
        &self,
        id: i64,
        body_text: &str,
        body_html: &str,
        downloaded: bool,
        eml_path: Option<&str>,
        attachments: &[NewAttachment],
    ) -> Result<()> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let has = !attachments.iter().all(|a| a.inline);
        // 摘要先是主题顶着，正文到了就换成正文开头
        let snippet = make_snippet(body_text, body_html);
        tx.execute(
            "UPDATE messages SET body_text = ?2, body_html = ?3, downloaded = ?4, \
               eml_path = COALESCE(?5, eml_path), has_attachments = ?6, attachment_count = ?7, \
               snippet = CASE WHEN ?8 = '' THEN snippet ELSE ?8 END \
             WHERE id = ?1",
            params![
                id,
                body_text,
                body_html,
                downloaded,
                eml_path,
                has,
                attachments.len() as i32,
                snippet
            ],
        )?;
        insert_attachments(&tx, id, attachments)?;
        // 正文变了要重建这一条的全文索引
        tx.execute("DELETE FROM messages_fts WHERE rowid = ?1", params![id])?;
        tx.execute(
            "INSERT INTO messages_fts(rowid, subject, from_name, from_email, recipients, \
               body_text, snippet) \
             SELECT id, fts_text(subject), fts_text(from_name), fts_text(from_email), \
               fts_text(recipients), fts_text(body_text), fts_text(snippet) \
             FROM messages WHERE id = ?1",
            params![id],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn list_messages(&self, f: &MsgFilter) -> Result<(Vec<MessageSummary>, i64)> {
        let parsed = f
            .query
            .as_deref()
            .filter(|q| !q.trim().is_empty())
            .map(parse_query)
            .unwrap_or_default();
        let (where_sql, params) = build_where(f, &parsed);
        let limit = f.limit.unwrap_or(200).clamp(1, 2000);
        let offset = f.offset.unwrap_or(0).max(0);
        let conn = self.lock();

        let total: i64 = conn.query_row(
            &format!(
                "SELECT COUNT(*) FROM messages m \
                 JOIN folders f ON f.id = m.folder_id JOIN accounts a ON a.id = m.account_id \
                 {where_sql}"
            ),
            params_from_iter(params.iter().map(|p| p.as_ref())),
            |r| r.get(0),
        )?;

        let limit_p: Box<dyn ToSql> = Box::new(limit);
        let offset_p: Box<dyn ToSql> = Box::new(offset);
        let mut stmt = conn.prepare(&format!(
            "SELECT {SUMMARY_COLS} FROM messages m \
             JOIN folders f ON f.id = m.folder_id JOIN accounts a ON a.id = m.account_id \
             LEFT JOIN contacts c ON c.email = m.from_email \
             LEFT JOIN accounts sa ON lower(sa.email) = lower(m.from_email) \
             LEFT JOIN contacts rc ON lower(rc.email) = lower(json_extract(m.to_addrs, '$[0].email')) \
            {where_sql} ORDER BY m.date DESC, m.id DESC LIMIT ? OFFSET ?"
        ))?;
        let rows = stmt
            .query_map(
                params_from_iter(
                    params
                        .iter()
                        .map(|p| p.as_ref())
                        .chain(std::iter::once(limit_p.as_ref()))
                        .chain(std::iter::once(offset_p.as_ref())),
                ),
                summary_row,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok((rows, total))
    }

    pub fn get_summary(&self, id: i64) -> Result<MessageSummary> {
        let conn = self.lock();
        conn.query_row(
            &format!(
                "SELECT {SUMMARY_COLS} FROM messages m \
                 JOIN folders f ON f.id = m.folder_id JOIN accounts a ON a.id = m.account_id \
                 LEFT JOIN contacts c ON c.email = m.from_email \
                 LEFT JOIN accounts sa ON lower(sa.email) = lower(m.from_email) \
                 LEFT JOIN contacts rc ON lower(rc.email) = lower(json_extract(m.to_addrs, '$[0].email')) \
                 WHERE m.id = ?1"
            ),
            params![id],
            summary_row,
        )
        .optional()?
        .ok_or(Error::MessageNotFound)
    }

    pub fn get_detail(&self, id: i64) -> Result<MessageDetail> {
        let conn = self.lock();
        let summary = conn
            .query_row(
                &format!(
                    "SELECT {SUMMARY_COLS} FROM messages m \
                     JOIN folders f ON f.id = m.folder_id JOIN accounts a ON a.id = m.account_id \
                     LEFT JOIN contacts c ON c.email = m.from_email \
                     LEFT JOIN accounts sa ON lower(sa.email) = lower(m.from_email) \
                     LEFT JOIN contacts rc ON lower(rc.email) = lower(json_extract(m.to_addrs, '$[0].email')) \
                     WHERE m.id = ?1"
                ),
                params![id],
                summary_row,
            )
            .optional()?
            .ok_or(Error::MessageNotFound)?;
        let (bcc, reply_to, in_reply_to, refs, body_text, body_html, eml_path, headers): (
            String,
            String,
            Option<String>,
            String,
            String,
            String,
            Option<String>,
            Option<String>,
        ) = conn.query_row(
            "SELECT bcc_addrs, reply_to_addrs, in_reply_to, refs, body_text, body_html, \
               eml_path, headers FROM messages WHERE id = ?1",
            params![id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            },
        )?;
        let attachments = Self::list_attachments_conn(&conn, id)?;
        Ok(MessageDetail {
            summary,
            bcc: address::from_json(&bcc),
            reply_to: address::from_json(&reply_to),
            in_reply_to,
            references: refs
                .split_whitespace()
                .map(normalize_msg_id)
                .flatten()
                .collect(),
            body_text,
            body_html,
            attachments,
            eml_available: eml_path.is_some(),
            headers: headers
                .and_then(|h| serde_json::from_str(&h).ok())
                .unwrap_or(serde_json::Value::Null),
        })
    }

    fn list_attachments_conn(
        conn: &rusqlite::Connection,
        message_id: i64,
    ) -> Result<Vec<Attachment>> {
        let mut stmt = conn.prepare(&format!(
            "SELECT {ATT_COLS} FROM attachments WHERE message_id = ?1 ORDER BY idx"
        ))?;
        let rows = stmt
            .query_map(params![message_id], attachment_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn list_attachments(&self, message_id: i64) -> Result<Vec<Attachment>> {
        Self::list_attachments_conn(&self.lock(), message_id)
    }

    pub fn get_attachment(&self, id: i64) -> Result<Attachment> {
        self.lock()
            .query_row(
                &format!("SELECT {ATT_COLS} FROM attachments WHERE id = ?1"),
                params![id],
                attachment_row,
            )
            .optional()?
            .ok_or(Error::AttachmentNotFound(id))
    }

    pub fn eml_path_of(&self, id: i64) -> Result<Option<String>> {
        let conn = self.lock();
        Ok(conn
            .query_row(
                "SELECT eml_path FROM messages WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .optional()?
            .flatten())
    }

    pub fn set_flags(
        &self,
        ids: &[i64],
        unread: Option<bool>,
        starred: Option<bool>,
    ) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        for id in ids {
            let mut sets = Vec::new();
            if let Some(u) = unread {
                sets.push(format!("unread = {}", u as i32));
            }
            if let Some(s) = starred {
                sets.push(format!("starred = {}", s as i32));
            }
            if sets.is_empty() {
                continue;
            }
            tx.execute(
                &format!("UPDATE messages SET {} WHERE id = ?", sets.join(", ")),
                params![id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// 本地删除一封邮件的缓存（服务器上的操作由同步线程负责）。
    pub fn delete_message(&self, id: i64) -> Result<()> {
        self.lock()
            .execute("DELETE FROM messages WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// 服务器上已经不存在的 uid 从本地移除，返回删除数量。
    pub fn delete_missing(&self, folder_id: i64, keep_uids: &[u32]) -> Result<usize> {
        let conn = self.lock();
        let existing: Vec<(i64, u32)> = {
            let mut stmt = conn.prepare(
                "SELECT id, uid FROM messages WHERE folder_id = ?1 AND uid IS NOT NULL",
            )?;
            let rows = stmt
                .query_map(params![folder_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        };
        let keep: std::collections::HashSet<u32> = keep_uids.iter().copied().collect();
        let mut removed = 0;
        for (id, uid) in existing {
            if !keep.contains(&uid) {
                conn.execute("DELETE FROM messages WHERE id = ?1", params![id])?;
                removed += 1;
            }
        }
        Ok(removed)
    }

    pub fn folder_uids(&self, folder_id: i64) -> Result<Vec<(u32, i64)>> {
        let conn = self.lock();
        let mut stmt =
            conn.prepare("SELECT uid, id FROM messages WHERE folder_id = ?1 AND uid IS NOT NULL")?;
        let rows = stmt
            .query_map(params![folder_id], |r| Ok((r.get::<_, i64>(0)? as u32, r.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// 最近的发件人，用于自动收集联系人：只看还没记录过的外部地址。
    pub fn recent_senders(&self, limit: i64) -> Result<Vec<(String, String, i64)>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT from_name, from_email, MAX(date) \
             FROM messages m JOIN folders f ON f.id = m.folder_id \
             WHERE m.from_email <> '' AND f.role NOT IN ('sent', 'drafts') \
             GROUP BY lower(from_email) ORDER BY MAX(date) DESC LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(params![limit], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// 用来给某封邮件补 \Answered / \Forwarded 标记。
    pub fn mark_answered(&self, id: i64, forwarded: bool) -> Result<()> {
        self.lock().execute(
            if forwarded {
                "UPDATE messages SET forwarded = 1 WHERE id = ?1"
            } else {
                "UPDATE messages SET answered = 1 WHERE id = ?1"
            },
            params![id],
        )?;
        Ok(())
    }

    /// 把一封本地邮件移动到另一个文件夹（草稿/发送流程里用）。
    pub fn move_local(&self, id: i64, to_folder: i64) -> Result<()> {
        self.lock().execute(
            "UPDATE messages SET folder_id = ?2 WHERE id = ?1",
            params![id, to_folder],
        )?;
        Ok(())
    }

    /// 离线/乐观移动：先把 uid 摘掉。服务器真正移过去后 uid 会变，
    /// 目标文件夹同步时会按 Message-ID 把这条记录认领回去，不会出现两份。
    pub fn detach_uid(&self, id: i64) -> Result<()> {
        self.lock()
            .execute("UPDATE messages SET uid = NULL WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// 本地留档、服务器"已发送"里还没有的邮件（uid 为空），且还没补传过。
    /// 返回 (id, 原文路径, 发送时间)。
    pub fn local_sent(&self, folder_id: i64, older_than: i64) -> Result<Vec<(i64, String, i64)>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, eml_path, date, headers FROM messages \
             WHERE folder_id = ?1 AND uid IS NULL AND eml_path IS NOT NULL AND added_at < ?2 ORDER BY id",
        )?;
        let rows = stmt
            .query_map(params![folder_id, older_than], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, String>(3)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows
            .into_iter()
            .filter(|(_, _, _, headers)| !headers.contains("mailhub_pushed"))
            .map(|(id, path, date, _)| (id, path, date))
            .collect())
    }

    /// 记一下"这封已经补传到服务器了"，防止服务器不改 Message-ID 的情况下重复上传
    pub fn mark_pushed(&self, id: i64) -> Result<()> {
        let conn = self.lock();
        let headers: String = conn
            .query_row("SELECT headers FROM messages WHERE id = ?1", params![id], |r| r.get(0))
            .unwrap_or_else(|_| "{}".into());
        let mut v: serde_json::Value = serde_json::from_str(&headers).unwrap_or(serde_json::Value::Object(Default::default()));
        if let Some(obj) = v.as_object_mut() {
            obj.insert("mailhub_pushed".into(), serde_json::Value::Bool(true));
        }
        conn.execute("UPDATE messages SET headers = ?2 WHERE id = ?1", params![id, v.to_string()])?;
        Ok(())
    }

    /// 回复/转发成功后，把原邮件标成已回复
    pub fn mark_answered_by_msg_id(&self, message_id: &str, forwarded: bool) -> Result<()> {
        self.lock().execute(
            "UPDATE messages SET answered = 1, forwarded = MAX(forwarded, ?2) WHERE message_id = ?1",
            params![message_id, forwarded],
        )?;
        Ok(())
    }
}

fn insert_attachments(
    conn: &rusqlite::Connection,
    message_id: i64,
    attachments: &[NewAttachment],
) -> Result<()> {
    conn.execute(
        "DELETE FROM attachments WHERE message_id = ?1",
        params![message_id],
    )?;
    for a in attachments {
        conn.execute(
            "INSERT INTO attachments(message_id, idx, filename, content_type, size, content_id, \
               inline) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                message_id,
                a.idx,
                a.filename,
                a.content_type,
                a.size,
                a.content_id,
                a.inline
            ],
        )?;
    }
    Ok(())
}

fn recipients_text(m: &NewMessage) -> String {
    let mut all = vec![address::to_text(&m.to), address::to_text(&m.cc)];
    all.retain(|s| !s.is_empty());
    all.join(", ")
}

/// 摘要：优先用纯文本正文，没有就现转一份。
pub fn make_snippet(body_text: &str, body_html: &str) -> String {
    if !body_text.trim().is_empty() {
        text::snippet(body_text, 160)
    } else if !body_html.trim().is_empty() {
        text::snippet(&text::html_to_text(body_html), 160)
    } else {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{now, Store};

    fn setup() -> (Store, String, i64) {
        let store = Store::open_memory().unwrap();
        let acc = Account {
            id: "a1".into(),
            email: "me@163.com".into(),
            display_name: "我".into(),
            label: "me".into(),
            provider: "163".into(),
            imap: ServerConf::default(),
            smtp: ServerConf::default(),
            tls_mode: TlsMode::Strict,
            is_default: true,
            enabled: true,
            poll_interval_secs: 60,
            idle_enabled: true,
            initial_sync_days: 90,
            sort: 0,
            created_at: now(),
        };
        store.insert_account(&acc).unwrap();
        let inbox = store
            .upsert_folder("a1", "INBOX", "INBOX", FolderRole::Inbox, "/", 0)
            .unwrap();
        (store, acc.id, inbox)
    }

    fn msg(folder: i64, uid: u32, subject: &str, from: &str, body: &str, date: i64) -> NewMessage {
        NewMessage {
            account_id: "a1".into(),
            folder_id: folder,
            uid: Some(uid),
            message_id: Some(format!("m{uid}@x")),
            subject: subject.into(),
            from: Addr::new("张三", from),
            to: vec![Addr::email_only("me@163.com")],
            date,
            unread: true,
            body_text: body.into(),
            snippet: text::snippet(body, 160),
            ..Default::default()
        }
    }

    #[test]
    fn upsert_and_list() {
        let (store, _, inbox) = setup();
        let (id, is_new) = store
            .upsert_message(&msg(inbox, 1, "发票", "a@b.com", "请开发票，谢谢", 1000))
            .unwrap();
        assert!(is_new);
        let (_, is_new2) = store
            .upsert_message(&msg(inbox, 1, "发票", "a@b.com", "请开发票，谢谢", 1000))
            .unwrap();
        assert!(!is_new2);
        store
            .upsert_message(&msg(inbox, 2, "周报", "c@d.com", "本周工作 HTML report", 2000))
            .unwrap();

        let (rows, total) = store
            .list_messages(&MsgFilter {
                folder_id: Some(inbox),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(total, 2);
        assert_eq!(rows[0].id, id + 1);
        assert_eq!(rows[0].account_email.as_deref(), Some("me@163.com"));
        assert_eq!(rows[0].folder_role, Some(FolderRole::Inbox));
    }

    #[test]
    fn chinese_full_text_search() {
        let (store, _, inbox) = setup();
        store
            .upsert_message(&msg(inbox, 1, "发票", "zhang@x.com", "请帮我开一张发票", 1))
            .unwrap();
        store
            .upsert_message(&msg(inbox, 2, "周报", "li@x.com", "Invoice for last week", 2))
            .unwrap();
        store
            .upsert_message(&msg(inbox, 3, "合同", "wang@x.com", "发票，合同都已寄出", 3))
            .unwrap();

        let search = |q: &str| {
            let (rows, total) = store
                .list_messages(&MsgFilter {
                    folder_id: Some(inbox),
                    query: Some(q.into()),
                    ..Default::default()
                })
                .unwrap();
            assert_eq!(total as usize, rows.len());
            rows.iter().map(|r| r.subject.clone()).collect::<Vec<_>>()
        };
        assert_eq!(search("发票"), vec!["合同", "发票"]);
        assert_eq!(search("一张发票"), vec!["发票"]);
        assert_eq!(search("发票 合同"), vec!["合同"]);
        assert_eq!(search("invo"), vec!["周报"]);
        assert_eq!(search("from:zhang"), vec!["发票"]);
        assert_eq!(search("subject:周报 is:unread"), vec!["周报"]);
        assert_eq!(search("不存在"), Vec::<String>::new());
    }

    #[test]
    fn set_body_rebuilds_index() {
        let (store, _, inbox) = setup();
        let (id, _) = store
            .upsert_message(&msg(inbox, 1, "空", "a@b.com", "", 1))
            .unwrap();
        let find = |q: &str| {
            store
                .list_messages(&MsgFilter {
                    folder_id: Some(inbox),
                    query: Some(q.into()),
                    ..Default::default()
                })
                .unwrap()
                .1
        };
        assert_eq!(find("验收"), 0);
        store
            .set_body(
                id,
                "请验收设备",
                "",
                true,
                None,
                &[NewAttachment {
                    idx: 1,
                    filename: "a.pdf".into(),
                    content_type: "application/pdf".into(),
                    size: 10,
                    content_id: None,
                    inline: false,
                }],
            )
            .unwrap();
        assert_eq!(find("验收"), 1);
        let detail = store.get_detail(id).unwrap();
        assert_eq!(detail.attachments.len(), 1);
        assert!(detail.summary.has_attachments);
        assert!(detail.summary.downloaded);
    }

    #[test]
    fn local_sent_is_adopted_by_uid() {
        let (store, _, _) = setup();
        let sent = store
            .upsert_folder("a1", "&XfJT0ZAB-", "已发送", FolderRole::Sent, "/", 1)
            .unwrap();
        let mut local = msg(sent, 0, "发出的", "me@163.com", "内容", 5);
        local.uid = None;
        local.unread = false;
        local.message_id = Some("same@x".into());
        let (id, _) = store.upsert_message(&local).unwrap();
        let mut remote = msg(sent, 77, "发出的", "me@163.com", "内容", 5);
        remote.unread = false;
        remote.message_id = Some("same@x".into());
        let (id2, is_new) = store.upsert_message(&remote).unwrap();
        assert_eq!(id, id2);
        assert!(!is_new);
        assert_eq!(store.get_summary(id).unwrap().uid, Some(77));
    }

    #[test]
    fn delete_missing_keeps_known() {
        let (store, _, inbox) = setup();
        for uid in 1..=5 {
            store
                .upsert_message(&msg(inbox, uid, "m", "a@b.com", "x", uid as i64))
                .unwrap();
        }
        let removed = store.delete_missing(inbox, &[1, 3, 5]).unwrap();
        assert_eq!(removed, 2);
        assert_eq!(store.folder_uids(inbox).unwrap().len(), 3);
        let folders = store.list_folders("a1").unwrap();
        assert_eq!(folders[0].total, 3);
        assert_eq!(folders[0].unread, 3);
    }
    #[test]
    fn moved_message_is_adopted_in_target_folder() {
        let (store, _, inbox) = setup();
        let archive = store
            .upsert_folder("a1", "Archives", "Archives", FolderRole::Archive, "/", 50)
            .unwrap();
        let (id, _) = store
            .upsert_message(&msg(inbox, 7, "合同", "a@b.com", "附件是合同", 1000))
            .unwrap();

        // 离线时先在本地挪过去（uid 摘掉），服务器移完后目标文件夹同步看到新 uid
        store.move_local(id, archive).unwrap();
        store.detach_uid(id).unwrap();
        let mut on_server = msg(archive, 42, "合同", "a@b.com", "附件是合同", 1000);
        on_server.message_id = Some("m7@x".into());
        let (adopted, is_new) = store.upsert_message(&on_server).unwrap();
        assert_eq!(adopted, id);
        assert!(!is_new);
        assert_eq!(store.get_summary(id).unwrap().uid, Some(42));
        let (list, total) = store
            .list_messages(&MsgFilter {
                account_id: Some("a1".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(total, 1);
        assert_eq!(list[0].folder_id, archive);
    }

    #[test]
    // 列表上的分类标签：收件标发件人的、已发送标第一个收件人的、自己发的标不出标签只留 is_self 标志
    fn sender_tag_follows_contact_and_self() {
        let (store, _, inbox) = setup();
        store
            .upsert_contact(
                &ContactInput {
                    id: None,
                    name: "客户甲".into(),
                    email: "client@x.com".into(),
                    note: String::new(),
                    group: "客户".into(),
                },
                "manual",
            )
            .unwrap();

        // 收件：发件人在通讯录里有标签
        let (incoming, _) = store
            .upsert_message(&msg(inbox, 1, "报价", "Client@X.com", "报价单", 1000))
            .unwrap();
        let s = store.get_summary(incoming).unwrap();
        assert_eq!(s.sender_tag.as_deref(), Some("客户"));
        assert!(!s.sender_is_self);

        // 自己账号发的（大小写不同也要算）：不给标签，只标 is_self
        let mut self_sent = msg(inbox, 2, "自测", "Me@163.com", "自己发给自己", 1100);
        self_sent.from = Addr::new("我", "Me@163.com");
        let (self_id, _) = store.upsert_message(&self_sent).unwrap();
        let s = store.get_summary(self_id).unwrap();
        assert!(s.sender_is_self);
        assert_eq!(s.sender_tag, None);

        // 已发送：标第一个收件人的标签
        let sent = store
            .upsert_folder("a1", "Sent", "已发送", FolderRole::Sent, "/", 1)
            .unwrap();
        let mut out = msg(sent, 3, "合同", "me@163.com", "合同见附件", 1200);
        out.to = vec![Addr::email_only("client@x.com"), Addr::email_only("other@y.com")];
        let (out_id, _) = store.upsert_message(&out).unwrap();
        let s = store.get_summary(out_id).unwrap();
        assert_eq!(s.sender_tag.as_deref(), Some("客户"));
        assert!(s.sender_is_self);

        // 发件人不在通讯录：无标签
        let (plain, _) = store
            .upsert_message(&msg(inbox, 4, "通知", "stranger@z.com", "普通通知", 1300))
            .unwrap();
        let s = store.get_summary(plain).unwrap();
        assert_eq!(s.sender_tag, None);
        assert!(!s.sender_is_self);
    }

    #[test]
    fn message_without_id_is_adopted_by_subject_and_sender() {
        let (store, _, inbox) = setup();
        let mut m = msg(inbox, 3, "无编号", "c@d.com", "正文", 1234);
        m.message_id = None;
        let (id, _) = store.upsert_message(&m).unwrap();
        store.detach_uid(id).unwrap();
        let (again, is_new) = store.upsert_message(&m).unwrap();
        assert_eq!(again, id);
        assert!(!is_new);
    }
}

impl Store {
    /// 同步线程按 UID 回写服务器上的已读/星标（别的客户端改过）
    pub fn set_flags_by_uid(
        &self,
        folder_id: i64,
        uid: u32,
        unread: bool,
        starred: bool,
    ) -> Result<()> {
        self.lock().execute(
            "UPDATE messages SET unread = ?3, starred = ?4 WHERE folder_id = ?1 AND uid = ?2",
            params![folder_id, uid, unread, starred],
        )?;
        Ok(())
    }

    /// 某个文件夹里还没下载正文的邮件（按时间倒序），用于后台补全
    pub fn undownloaded(&self, folder_id: i64, limit: i64) -> Result<Vec<(i64, u32)>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, uid FROM messages WHERE folder_id = ?1 AND downloaded = 0 \
             AND uid IS NOT NULL ORDER BY date DESC LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(params![folder_id, limit], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
}
