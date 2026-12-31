//! 本地收信规则：条件匹配、手动批量应用、新邮件自动归档。

use std::collections::HashSet;

use rusqlite::{params, OptionalExtension, Row};

use crate::address;
use crate::db::Store;
use crate::error::*;
use crate::model::*;

const RULE_COLS: &str = "id, name, enabled, sort, conditions, folder_ids, active_since, created_at, updated_at";

fn parse_conditions(raw: &str) -> RuleConditions {
    serde_json::from_str(raw).unwrap_or_default()
}

fn dedup_ids(ids: impl IntoIterator<Item = i64>) -> Vec<i64> {
    let mut seen = HashSet::new();
    ids.into_iter().filter(|id| seen.insert(*id)).collect()
}

fn parse_folder_ids(raw: &str) -> Vec<i64> {
    let ids: Vec<i64> = serde_json::from_str(raw).unwrap_or_default();
    dedup_ids(ids)
}

fn rule_row(r: &Row) -> rusqlite::Result<LocalRule> {
    let conditions_raw: String = r.get(4)?;
    let folder_ids_raw: String = r.get(5)?;
    Ok(LocalRule {
        id: r.get(0)?,
        name: r.get(1)?,
        enabled: r.get::<_, i64>(2)? != 0,
        sort: r.get(3)?,
        conditions: parse_conditions(&conditions_raw),
        folder_ids: parse_folder_ids(&folder_ids_raw),
        active_since: r.get(6)?,
        created_at: r.get(7)?,
        updated_at: r.get(8)?,
    })
}

fn get_rule_conn(conn: &rusqlite::Connection, id: i64) -> Result<LocalRule> {
    conn.query_row(
        &format!("SELECT {RULE_COLS} FROM rules WHERE id = ?1"),
        params![id],
        rule_row,
    )
    .optional()?
    .ok_or_else(|| Error::NotFound(format!("规则不存在: {id}")))
}

fn list_rules_conn(conn: &rusqlite::Connection, only_enabled: bool) -> Result<Vec<LocalRule>> {
    let sql = if only_enabled {
        format!("SELECT {RULE_COLS} FROM rules WHERE enabled = 1 ORDER BY sort, id")
    } else {
        format!("SELECT {RULE_COLS} FROM rules ORDER BY sort, id")
    };
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt
        .query_map([], rule_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// 规则匹配需要的邮件字段（小写缓存好，比较时忽略大小写）
struct RuleMessage {
    id: i64,
    from_name: String,
    from_email: String,
    to_text: String,
    subject: String,
    body_text: String,
    has_attachments: bool,
}

const RULE_MESSAGE_COLS: &str = "m.id, m.from_name, m.from_email, m.recipients, m.to_addrs, \
    m.cc_addrs, m.bcc_addrs, m.subject, m.body_text, m.has_attachments FROM messages m";

fn rule_message_row(r: &Row) -> rusqlite::Result<RuleMessage> {
    let recipients: String = r.get(3)?;
    let to_addrs: String = r.get(4)?;
    let cc_addrs: String = r.get(5)?;
    let bcc_addrs: String = r.get(6)?;
    let mut parts = Vec::new();
    if !recipients.trim().is_empty() {
        parts.push(recipients);
    }
    for raw in [to_addrs, cc_addrs, bcc_addrs] {
        let addrs = address::from_json(&raw);
        let text = address::to_text(&addrs);
        if !text.is_empty() {
            parts.push(text);
        }
    }
    let to_text = parts.join(", ").to_lowercase();
    Ok(RuleMessage {
        id: r.get(0)?,
        from_name: r.get::<_, String>(1)?.to_lowercase(),
        from_email: r.get::<_, String>(2)?.to_lowercase(),
        to_text,
        subject: r.get::<_, String>(7)?.to_lowercase(),
        body_text: r.get::<_, String>(8)?.to_lowercase(),
        has_attachments: r.get(9)?,
    })
}

fn load_rule_messages(conn: &rusqlite::Connection) -> Result<Vec<RuleMessage>> {
    let mut stmt = conn.prepare(&format!("SELECT {RULE_MESSAGE_COLS} ORDER BY m.id"))?;
    let rows = stmt
        .query_map([], rule_message_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

fn load_rule_message(conn: &rusqlite::Connection, message_id: i64) -> Result<RuleMessage> {
    conn.query_row(
        &format!("SELECT {RULE_MESSAGE_COLS} WHERE m.id = ?1"),
        params![message_id],
        rule_message_row,
    )
    .optional()?
    .ok_or(Error::MessageNotFound)
}

struct CompiledConditions {
    from: Option<String>,
    to: Option<String>,
    subject: Option<String>,
    keywords: Option<String>,
    has_attachments: Option<bool>,
}

fn needle(s: &str) -> Option<String> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_lowercase())
    }
}

impl CompiledConditions {
    fn new(c: &RuleConditions) -> Self {
        Self {
            from: needle(&c.from),
            to: needle(&c.to),
            subject: needle(&c.subject),
            keywords: needle(&c.keywords),
            has_attachments: c.has_attachments,
        }
    }

    fn matches(&self, msg: &RuleMessage) -> bool {
        if let Some(n) = &self.from {
            if !msg.from_name.contains(n) && !msg.from_email.contains(n) {
                return false;
            }
        }
        if let Some(n) = &self.to {
            if !msg.to_text.contains(n) {
                return false;
            }
        }
        if let Some(n) = &self.subject {
            if !msg.subject.contains(n) {
                return false;
            }
        }
        if let Some(n) = &self.keywords {
            if !msg.subject.contains(n) && !msg.body_text.contains(n) {
                return false;
            }
        }
        if let Some(want) = self.has_attachments {
            if msg.has_attachments != want {
                return false;
            }
        }
        true
    }
}

fn load_memberships(conn: &rusqlite::Connection) -> Result<HashSet<(i64, i64)>> {
    let mut stmt = conn.prepare("SELECT message_id, folder_id FROM message_local_folders")?;
    let rows = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<Vec<(i64, i64)>>>()?;
    Ok(rows.into_iter().collect())
}

impl Store {
    pub fn list_rules(&self) -> Result<Vec<LocalRule>> {
        let conn = self.lock();
        list_rules_conn(&conn, false)
    }

    pub fn get_rule(&self, id: i64) -> Result<LocalRule> {
        let conn = self.lock();
        get_rule_conn(&conn, id)
    }

    /// 新建/更新规则。sort 只在新建时自动递增；update 保留原来的 sort。
    /// enabled 的 active_since：新建时记为当前时间；停用->启用重置为当前时间；保持启用不变。
    pub fn save_rule(&self, input: &LocalRuleInput) -> Result<LocalRule> {
        let name = input.name.trim().to_string();
        if name.is_empty() {
            return Err(Error::config("请填写规则名称"));
        }
        let conditions = RuleConditions {
            from: input.conditions.from.trim().to_string(),
            to: input.conditions.to.trim().to_string(),
            subject: input.conditions.subject.trim().to_string(),
            keywords: input.conditions.keywords.trim().to_string(),
            has_attachments: input.conditions.has_attachments,
        };
        let meaningful = !conditions.from.is_empty()
            || !conditions.to.is_empty()
            || !conditions.subject.is_empty()
            || !conditions.keywords.is_empty()
            || conditions.has_attachments.is_some();
        if !meaningful {
            return Err(Error::config("规则至少要填写一个条件"));
        }
        let folder_ids = dedup_ids(input.folder_ids.iter().copied());
        if folder_ids.is_empty() {
            return Err(Error::config("规则至少要选择一个本地文件夹"));
        }
        let conditions_json = serde_json::to_string(&conditions)?;
        let folder_ids_json = serde_json::to_string(&folder_ids)?;

        let id = {
            let mut conn = self.lock();
            let tx = conn.transaction()?;
            for fid in &folder_ids {
                let exists: Option<i64> = tx
                    .query_row(
                        "SELECT id FROM local_folders WHERE id = ?1",
                        params![fid],
                        |r| r.get(0),
                    )
                    .optional()?;
                if exists.is_none() {
                    return Err(Error::config(format!("本地文件夹不存在: {fid}")));
                }
            }

            let now = super::now();
            let existing = match input.id {
                Some(id) => {
                    let row: Option<(bool, i64, i64, i64)> = tx
                        .query_row(
                            "SELECT enabled, sort, active_since, updated_at FROM rules WHERE id = ?1",
                            params![id],
                            |r| Ok((r.get::<_, i64>(0)? != 0, r.get(1)?, r.get(2)?, r.get(3)?)),
                        )
                        .optional()?;
                    let Some((old_enabled, _old_sort, old_active_since, old_updated)) = row else {
                        return Err(Error::NotFound(format!("规则不存在: {id}")));
                    };
                    let active_since = if input.enabled && !old_enabled {
                        now
                    } else {
                        old_active_since
                    };
                    tx.execute(
                        "UPDATE rules SET name = ?2, enabled = ?3, conditions = ?4, \
                           folder_ids = ?5, active_since = ?6, updated_at = ?7 WHERE id = ?1",
                        params![
                            id,
                            name,
                            input.enabled as i32,
                            conditions_json,
                            folder_ids_json,
                            active_since,
                            super::bump(old_updated)
                        ],
                    )?;
                    id
                }
                None => {
                    let sort: i64 = tx.query_row(
                        "SELECT COALESCE(MAX(sort), -1) + 1 FROM rules",
                        [],
                        |r| r.get(0),
                    )?;
                    // 新建的规则（包括停用的）active_since 都从当前时间起算；
                    // 停用的等启用时再重置成启用那一刻
                    tx.execute(
                        "INSERT INTO rules(name, enabled, sort, conditions, folder_ids, \
                           active_since, created_at, updated_at, sync_id) \
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?6, ?7)",
                        params![
                            name,
                            input.enabled as i32,
                            sort,
                            conditions_json,
                            folder_ids_json,
                            now,
                            uuid::Uuid::new_v4().simple().to_string()
                        ],
                    )?;
                    tx.last_insert_rowid()
                }
            };
            tx.commit()?;
            existing
        };
        // 读回结果要等连接锁释放，避免死锁
        self.get_rule(id)
    }

    pub fn delete_rule(&self, id: i64) -> Result<()> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let row: Option<(String, i64)> = tx
            .query_row(
                "SELECT sync_id, updated_at FROM rules WHERE id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((sync_id, old_updated)) = row {
            if !sync_id.is_empty() {
                crate::db::sync::record_tombstone(
                    &tx,
                    crate::db::sync::ENTITY_RULE,
                    &sync_id,
                    super::bump(old_updated),
                )?;
            }
        }
        tx.execute("DELETE FROM rules WHERE id = ?1", params![id])?;
        tx.commit()?;
        Ok(())
    }

    /// 手动应用规则。rule_id Some 时即使停用也应用；None 应用所有启用的规则。
    /// preview 只计算报告，不写任何归类记录。
    pub fn apply_rules(&self, rule_id: Option<i64>, preview: bool) -> Result<RuleApplyReport> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let rules = match rule_id {
            Some(id) => vec![get_rule_conn(&tx, id)?],
            None => list_rules_conn(&tx, true)?,
        };
        if rules.is_empty() {
            return Ok(RuleApplyReport::default());
        }
        let messages = load_rule_messages(&tx)?;
        let now = super::now();
        let mut existing = if preview {
            load_memberships(&tx)?
        } else {
            HashSet::new()
        };
        let mut matched_all: HashSet<i64> = HashSet::new();
        let mut added_all: i64 = 0;
        let mut per_rule = Vec::with_capacity(rules.len());
        for rule in rules {
            let compiled = CompiledConditions::new(&rule.conditions);
            let matched_ids: Vec<i64> = messages
                .iter()
                .filter(|m| compiled.matches(m))
                .map(|m| m.id)
                .collect();
            for id in &matched_ids {
                matched_all.insert(*id);
            }
            let mut added: i64 = 0;
            for mid in &matched_ids {
                for fid in &rule.folder_ids {
                    if preview {
                        if existing.insert((*mid, *fid)) {
                            added += 1;
                        }
                    } else {
                        let n = tx.execute(
                            "INSERT OR IGNORE INTO message_local_folders(message_id, folder_id, source, added_at) \
                             VALUES (?1, ?2, 'rule', ?3)",
                            params![mid, fid, now],
                        )?;
                        if n > 0 {
                            crate::db::sync::clear_link_tombstone(&tx, *mid, *fid)?;
                        }
                        added += n as i64;
                    }
                }
            }
            added_all += added;
            per_rule.push(RuleCount {
                rule_id: rule.id,
                name: rule.name,
                matched: matched_ids.len() as i64,
                added,
            });
        }
        if !preview {
            tx.commit()?;
        }
        Ok(RuleApplyReport {
            matched: matched_all.len() as i64,
            added: added_all,
            rules: per_rule,
        })
    }

    /// 同步线程收到新邮件并保存正文后调用：只跑启用的、active_since <= now 的规则。
    /// 直接用当前 Store 连接，不回调 Service，避免锁重入。
    pub fn apply_rules_to_message(&self, message_id: i64, now: i64) -> Result<usize> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let msg = load_rule_message(&tx, message_id)?;
        let rules: Vec<LocalRule> = {
            let mut stmt = tx.prepare(&format!(
                "SELECT {RULE_COLS} FROM rules WHERE enabled = 1 AND active_since <= ?1 ORDER BY sort, id"
            ))?;
            let rows = stmt
                .query_map(params![now], rule_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        };
        let mut added = 0usize;
        for rule in rules {
            if !CompiledConditions::new(&rule.conditions).matches(&msg) {
                continue;
            }
            for fid in &rule.folder_ids {
                let n = tx.execute(
                    "INSERT OR IGNORE INTO message_local_folders(message_id, folder_id, source, added_at) \
                     VALUES (?1, ?2, 'rule', ?3)",
                    params![message_id, fid, now],
                )?;
                if n > 0 {
                    crate::db::sync::clear_link_tombstone(&tx, message_id, *fid)?;
                }
                added += n;
            }
        }
        tx.commit()?;
        Ok(added)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::address::Addr;
    use crate::db::messages::{NewAttachment, NewMessage};
    use crate::db::testutil::account;
    use crate::model::FolderRole;

    fn setup() -> (Store, i64, i64) {
        let store = Store::open_memory().unwrap();
        store.insert_account(&account()).unwrap();
        let inbox = store
            .upsert_folder("a1", "INBOX", "INBOX", FolderRole::Inbox, "/", 0)
            .unwrap();
        let f1 = store
            .save_local_folder(&LocalFolderInput {
                id: None,
                name: "工作".into(),
                parent_id: None,
            })
            .unwrap()
            .id;
        let f2 = store
            .save_local_folder(&LocalFolderInput {
                id: None,
                name: "重要".into(),
                parent_id: None,
            })
            .unwrap()
            .id;
        (store, inbox, f1.max(f2))
    }

    fn folder(store: &Store, name: &str) -> i64 {
        store
            .save_local_folder(&LocalFolderInput {
                id: None,
                name: name.into(),
                parent_id: None,
            })
            .unwrap()
            .id
    }

    fn add_msg(store: &Store, inbox: i64, uid: u32, mut msg: NewMessage) -> i64 {
        msg.account_id = "a1".into();
        msg.folder_id = inbox;
        msg.uid = Some(uid);
        msg.message_id = Some(format!("<{uid}@x>"));
        if msg.from.email.is_empty() {
            msg.from = Addr::new("发件人", "sender@x.com");
        }
        if msg.to.is_empty() {
            msg.to = vec![Addr::email_only("me@163.com")];
        }
        if msg.date == 0 {
            msg.date = uid as i64;
        }
        msg.unread = true;
        if msg.body_text.is_empty() {
            msg.body_text = "正文".into();
        }
        store.upsert_message(&msg).unwrap().0
    }

    fn rule_input(name: &str, conditions: RuleConditions, folder_ids: Vec<i64>) -> LocalRuleInput {
        LocalRuleInput {
            id: None,
            name: name.into(),
            enabled: true,
            conditions,
            folder_ids,
        }
    }

    fn memberships(store: &Store, message_id: i64) -> Vec<(i64, String)> {
        let conn = store.lock();
        let mut stmt = conn
            .prepare(
                "SELECT folder_id, source FROM message_local_folders WHERE message_id = ?1 ORDER BY folder_id",
            )
            .unwrap();
        let rows = stmt
            .query_map(params![message_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        rows
    }

    #[test]
    fn rule_validation_and_sort_active_since() {
        let (store, _inbox, f1) = setup();
        // 空名、无条件、无文件夹、文件夹不存在都拒绝
        assert!(store
            .save_rule(&rule_input("  ", RuleConditions { subject: "x".into(), ..Default::default() }, vec![f1]))
            .is_err());
        assert!(store
            .save_rule(&rule_input("空规则", RuleConditions::default(), vec![f1]))
            .is_err());
        assert!(store
            .save_rule(&rule_input("无条件空白", RuleConditions { subject: "   ".into(), ..Default::default() }, vec![f1]))
            .is_err());
        assert!(store
            .save_rule(&rule_input("无目标", RuleConditions { subject: "x".into(), ..Default::default() }, vec![]))
            .is_err());
        assert!(store
            .save_rule(&rule_input("坏目标", RuleConditions { subject: "x".into(), ..Default::default() }, vec![999_999]))
            .is_err());

        let r1 = store
            .save_rule(&LocalRuleInput {
                id: None,
                name: "  第一条  ".into(),
                enabled: true,
                conditions: RuleConditions {
                    subject: " 发票 ".into(),
                    ..Default::default()
                },
                folder_ids: vec![f1, f1],
            })
            .unwrap();
        assert_eq!(r1.name, "第一条");
        assert_eq!(r1.conditions.subject, "发票");
        assert_eq!(r1.folder_ids, vec![f1], "folder_ids 去重");
        assert_eq!(r1.sort, 0);
        assert!(r1.active_since > 0);

        let r2 = store
            .save_rule(&LocalRuleInput {
                id: None,
                name: "第二条".into(),
                enabled: false,
                conditions: RuleConditions {
                    has_attachments: Some(true),
                    ..Default::default()
                },
                folder_ids: vec![f1],
            })
            .unwrap();
        assert_eq!(r2.sort, 1);
        assert!(r2.active_since > 0, "新建停用规则 active_since 也是当前时间");

        // 更新保留 sort；保持启用保留 active_since
        std::thread::sleep(std::time::Duration::from_secs(1));
        let updated = store
            .save_rule(&LocalRuleInput {
                id: Some(r1.id),
                name: "第一条改".into(),
                enabled: true,
                conditions: RuleConditions {
                    subject: "发票".into(),
                    ..Default::default()
                },
                folder_ids: vec![f1],
            })
            .unwrap();
        assert_eq!(updated.sort, 0);
        assert_eq!(updated.active_since, r1.active_since);

        // 停用 -> 启用重置 active_since
        let disabled = store
            .save_rule(&LocalRuleInput {
                id: Some(r2.id),
                name: "第二条".into(),
                enabled: false,
                conditions: RuleConditions {
                    has_attachments: Some(true),
                    ..Default::default()
                },
                folder_ids: vec![f1],
            })
            .unwrap();
        assert_eq!(disabled.active_since, r2.active_since);
        std::thread::sleep(std::time::Duration::from_secs(1));
        let enabled = store
            .save_rule(&LocalRuleInput {
                id: Some(r2.id),
                name: "第二条".into(),
                enabled: true,
                conditions: RuleConditions {
                    has_attachments: Some(true),
                    ..Default::default()
                },
                folder_ids: vec![f1],
            })
            .unwrap();
        assert!(enabled.active_since > r2.active_since);
    }

    #[test]
    fn matching_is_case_insensitive_and_and_across_fields() {
        let (store, inbox, _) = setup();
        let f1 = folder(&store, "目标");
        let m1 = add_msg(
            &store,
            inbox,
            1,
            NewMessage {
                from: Addr::new("Alice Wang", "alice@Example.com"),
                to: vec![Addr::new("Bob", "bob@x.com")],
                cc: vec![Addr::email_only("carol@x.com")],
                bcc: vec![Addr::email_only("dave@x.com")],
                subject: "PROJECT Invoice 2026".into(),
                body_text: "Please pay the invoice".into(),
                ..Default::default()
            },
        );
        let m2 = add_msg(
            &store,
            inbox,
            2,
            NewMessage {
                from: Addr::new("Alice", "alice@example.com"),
                subject: "Weekly Report".into(),
                body_text: "No invoice here".into(),
                has_attachments: true,
                ..Default::default()
            },
        );

        // from 匹配姓名或邮箱
        let r = rule_input(
            "from 姓名",
            RuleConditions { from: "ALICE WANG".into(), ..Default::default() },
            vec![f1],
        );
        let rep = store.apply_rules(Some(store.save_rule(&r).unwrap().id), false).unwrap();
        assert_eq!(rep.matched, 1);
        assert_eq!(rep.added, 1);

        let r_email = store
            .save_rule(&rule_input(
                "from 邮箱",
                RuleConditions { from: "example.COM".into(), ..Default::default() },
                vec![f1],
            ))
            .unwrap();
        store.delete_rule(store.list_rules().unwrap()[0].id).unwrap();
        let rep = store.apply_rules(Some(r_email.id), false).unwrap();
        assert_eq!(rep.matched, 2);

        // to 匹配 to/cc/bcc 的文本
        for (needle, expected) in [("bob@x.com", 1), ("CAROL@X.COM", 1), ("dave@x.com", 1), ("nobody", 0)] {
            let rule = store
                .save_rule(&rule_input(
                    "to",
                    RuleConditions { to: needle.into(), ..Default::default() },
                    vec![f1],
                ))
                .unwrap();
            let rep = store.apply_rules(Some(rule.id), true).unwrap();
            assert_eq!(rep.matched, expected, "to={needle}");
        }

        // keywords 匹配主题或正文
        let kw = store
            .save_rule(&rule_input(
                "关键字",
                RuleConditions { keywords: "invoice".into(), ..Default::default() },
                vec![f1],
            ))
            .unwrap();
        assert_eq!(store.apply_rules(Some(kw.id), true).unwrap().matched, 2);
        let kw2 = store
            .save_rule(&rule_input(
                "正文",
                RuleConditions { keywords: "please PAY".into(), ..Default::default() },
                vec![f1],
            ))
            .unwrap();
        assert_eq!(store.apply_rules(Some(kw2.id), true).unwrap().matched, 1);

        // 多字段 AND
        let and = store
            .save_rule(&rule_input(
                "AND",
                RuleConditions {
                    from: "alice".into(),
                    subject: "invoice".into(),
                    keywords: "please".into(),
                    ..Default::default()
                },
                vec![f1],
            ))
            .unwrap();
        let rep = store.apply_rules(Some(and.id), true).unwrap();
        assert_eq!(rep.matched, 1);

        // has_attachments
        let att = store
            .save_rule(&rule_input(
                "有附件",
                RuleConditions { has_attachments: Some(true), ..Default::default() },
                vec![f1],
            ))
            .unwrap();
        let rep = store.apply_rules(Some(att.id), true).unwrap();
        assert_eq!(rep.matched, 1);
        let no_att = store
            .save_rule(&rule_input(
                "无附件",
                RuleConditions { has_attachments: Some(false), ..Default::default() },
                vec![f1],
            ))
            .unwrap();
        assert_eq!(store.apply_rules(Some(no_att.id), true).unwrap().matched, 1);
        let _ = (m1, m2);
    }

    #[test]
    fn preview_does_not_write_and_apply_dedups_union() {
        let (store, inbox, f1) = setup();
        let f2 = folder(&store, "第二目标");
        let m1 = add_msg(
            &store,
            inbox,
            1,
            NewMessage { subject: "发票 一".into(), body_text: "正文".into(), ..Default::default() },
        );
        let m2 = add_msg(
            &store,
            inbox,
            2,
            NewMessage { subject: "发票 二".into(), body_text: "正文".into(), ..Default::default() },
        );
        let _m3 = add_msg(
            &store,
            inbox,
            3,
            NewMessage { subject: "周报".into(), body_text: "正文".into(), ..Default::default() },
        );
        let r1 = store
            .save_rule(&rule_input(
                "规则一",
                RuleConditions { subject: "发票".into(), ..Default::default() },
                vec![f1],
            ))
            .unwrap();
        let r2 = store
            .save_rule(&rule_input(
                "规则二",
                RuleConditions { subject: "发票".into(), ..Default::default() },
                vec![f2, f1],
            ))
            .unwrap();

        let preview = store.apply_rules(None, true).unwrap();
        assert_eq!(preview.matched, 2);
        assert_eq!(preview.added, 4, "两封邮件各加 f1 和 f2；r2 重复的 f1 不算");
        assert_eq!(preview.rules.len(), 2);
        assert_eq!(preview.rules[0].matched, 2);
        assert_eq!(preview.rules[0].added, 2);
        assert_eq!(preview.rules[1].matched, 2);
        assert_eq!(preview.rules[1].added, 2);
        assert_eq!(r2.sort, 1);
        assert!(memberships(&store, m1).is_empty(), "preview 不能写库");

        let applied = store.apply_rules(None, false).unwrap();
        assert_eq!(applied.matched, 2);
        assert_eq!(applied.added, 4);
        assert_eq!(memberships(&store, m1), vec![(r1.folder_ids[0], "rule".into()), (f2, "rule".into())]);
        assert_eq!(memberships(&store, m2).len(), 2);

        // 再应用一次：都还在，新增 0
        let again = store.apply_rules(None, false).unwrap();
        assert_eq!(again.matched, 2);
        assert_eq!(again.added, 0);

        // 指定停用规则也手动应用
        let r3 = store
            .save_rule(&LocalRuleInput {
                id: None,
                name: "停用".into(),
                enabled: false,
                conditions: RuleConditions { subject: "周报".into(), ..Default::default() },
                folder_ids: vec![f1],
            })
            .unwrap();
        let one = store.apply_rules(Some(r3.id), false).unwrap();
        assert_eq!(one.matched, 1);
        assert_eq!(one.added, 1);
        assert_eq!(one.rules.len(), 1);
        assert_eq!(one.rules[0].rule_id, r3.id);
        assert!(store.apply_rules(Some(999_999), false).is_err());

        // 手动归类已存在时再套规则不会覆盖 source，也不重复加
        let manual = store.set_local_folders(&[m1], f2, true).unwrap();
        assert_eq!(manual, 0);
    }

    #[test]
    fn auto_rules_respect_enabled_and_active_since() {
        let (store, inbox, f1) = setup();
        let f2 = folder(&store, "停用目标");
        let active = store
            .save_rule(&rule_input(
                "启用规则",
                RuleConditions { subject: "发票".into(), ..Default::default() },
                vec![f1],
            ))
            .unwrap();
        let disabled = store
            .save_rule(&LocalRuleInput {
                id: None,
                name: "停用规则".into(),
                enabled: false,
                conditions: RuleConditions { subject: "发票".into(), ..Default::default() },
                folder_ids: vec![f2],
            })
            .unwrap();
        let now = crate::db::now();
        let m = add_msg(
            &store,
            inbox,
            1,
            NewMessage { subject: "发票".into(), body_text: "正文".into(), ..Default::default() },
        );
        let added = store.apply_rules_to_message(m, now).unwrap();
        assert_eq!(added, 1);
        assert_eq!(memberships(&store, m), vec![(f1, "rule".into())]);
        let _ = (active, disabled);

        // 用早于规则 active_since 的时间不会应用
        let m2 = add_msg(
            &store,
            inbox,
            2,
            NewMessage { subject: "发票".into(), body_text: "正文".into(), ..Default::default() },
        );
        let early = store.apply_rules_to_message(m2, 1).unwrap();
        assert_eq!(early, 0);
        assert!(memberships(&store, m2).is_empty());
    }

    #[test]
    fn auto_rules_use_stored_body_and_attachments() {
        let (store, inbox, _) = setup();
        let f1 = folder(&store, "正文命中");
        let f2 = folder(&store, "附件命中");
        store
            .save_rule(&rule_input(
                "正文",
                RuleConditions { keywords: "验收".into(), ..Default::default() },
                vec![f1],
            ))
            .unwrap();
        store
            .save_rule(&rule_input(
                "附件",
                RuleConditions { has_attachments: Some(true), ..Default::default() },
                vec![f2],
            ))
            .unwrap();
        let m = add_msg(
            &store,
            inbox,
            1,
            NewMessage { subject: "普通".into(), body_text: String::new(), ..Default::default() },
        );
        // 头信息阶段还不该匹配正文/附件；正文保存后再跑规则
        assert_eq!(store.apply_rules_to_message(m, crate::db::now()).unwrap(), 0);
        store
            .set_body(
                m,
                "请验收设备",
                "",
                true,
                None,
                &[NewAttachment {
                    idx: 0,
                    filename: "a.pdf".into(),
                    content_type: "application/pdf".into(),
                    size: 10,
                    content_id: None,
                    inline: false,
                }],
            )
            .unwrap();
        assert_eq!(store.apply_rules_to_message(m, crate::db::now()).unwrap(), 2);
        assert_eq!(
            memberships(&store, m),
            vec![(f1, "rule".into()), (f2, "rule".into())]
        );
    }
}
