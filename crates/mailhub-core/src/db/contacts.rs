use rusqlite::{params, OptionalExtension, Row};

use crate::error::*;
use crate::model::{Contact, ContactInput};
use crate::db::Store;

const COLS: &str = "id, name, email, note, grp, source, hit_count, first_seen, last_seen, enabled, updated_at";

fn row(r: &Row) -> rusqlite::Result<Contact> {
    Ok(Contact {
        id: r.get(0)?,
        name: r.get(1)?,
        email: r.get(2)?,
        note: r.get(3)?,
        group: r.get(4)?,
        source: r.get(5)?,
        hit_count: r.get(6)?,
        first_seen: r.get(7)?,
        last_seen: r.get(8)?,
        enabled: r.get(9)?,
        updated_at: r.get(10)?,
    })
}

impl Store {
    /// search 为空返回全部；source 为空返回所有来源。
    pub fn list_contacts(&self, search: Option<&str>, source: Option<&str>) -> Result<Vec<Contact>> {
        let conn = self.lock();
        let like = search
            .filter(|s| !s.trim().is_empty())
            .map(|s| format!("%{}%", s.trim()));
        let src = source.filter(|s| !s.is_empty());
        let mut stmt = conn.prepare(&format!(
            "SELECT {COLS} FROM contacts \
             WHERE (?1 IS NULL OR name LIKE ?1 OR email LIKE ?1 OR note LIKE ?1 OR grp LIKE ?1) \
               AND (?2 IS NULL OR source = ?2) \
             ORDER BY source = 'manual' DESC, source = 'import' DESC, hit_count DESC, name"
        ))?;
        let rows = stmt
            .query_map(params![like, src], row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn get_contact(&self, id: i64) -> Result<Contact> {
        self.lock()
            .query_row(
                &format!("SELECT {COLS} FROM contacts WHERE id = ?1"),
                params![id],
                row,
            )
            .optional()?
            .ok_or_else(|| Error::general(format!("联系人不存在: {id}")))
    }

    pub fn contact_by_email(&self, email: &str) -> Result<Option<Contact>> {
        Ok(self.lock()
            .query_row(
                &format!("SELECT {COLS} FROM contacts WHERE email = ?1 COLLATE NOCASE"),
                params![email.trim()],
                row,
            )
            .optional()?)
    }

    /// 按邮箱新增或更新。已存在的记录保留来源和统计，只更新传入的非空字段。
    pub fn upsert_contact(&self, input: &ContactInput, source: &str) -> Result<Contact> {
        let now = super::now();
        let email = input.email.trim().to_string();
        if email.is_empty() {
            return Err(Error::general("联系人邮箱不能为空"));
        }
        let conn = self.lock();
        let existing: Option<Contact> = conn
            .query_row(
                &format!("SELECT {COLS} FROM contacts WHERE email = ?1 COLLATE NOCASE"),
                params![&email],
                row,
            )
            .optional()?;
        let name = input.name.trim().to_string();
        let note = input.note.trim().to_string();
        let group = input.group.trim().to_string();
        match existing {
            Some(c) => {
                let stamp = super::bump(c.updated_at);
                conn.execute(
                    "UPDATE contacts SET name = CASE WHEN ?2 = '' THEN name ELSE ?2 END, \
                       note = CASE WHEN ?3 = '' THEN note ELSE ?3 END, \
                       grp = CASE WHEN ?4 = '' THEN grp ELSE ?4 END, \
                       source = CASE WHEN ?5 = 'manual' THEN 'manual' ELSE source END, \
                       updated_at = ?6 \
                     WHERE id = ?1",
                    params![c.id, name, note, group, source, stamp],
                )?;
                Ok(Contact {
                    name: if name.is_empty() { c.name } else { name },
                    note: if note.is_empty() { c.note } else { note },
                    group: if group.is_empty() { c.group } else { group },
                    source: if source == "manual" {
                        "manual".into()
                    } else {
                        c.source
                    },
                    updated_at: stamp,
                    ..c
                })
            }
            None => {
                conn.execute(
                    "INSERT INTO contacts(name, email, note, grp, source, hit_count, first_seen, \
                       last_seen, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?6, ?6)",
                    params![name, email, note, group, source, now],
                )?;
                let id = conn.last_insert_rowid();
                Ok(Contact {
                    id,
                    name,
                    email,
                    note,
                    group,
                    source: source.to_string(),
                    hit_count: 0,
                    first_seen: now,
                    last_seen: now,
                    enabled: true,
                    updated_at: now,
                })
            }
        }
    }

    /// 从邮件往来自动收集：没见过的发件人建一条 source=auto，见过的累加次数。
    pub fn touch_sender(&self, email: &str, name: &str, at: i64) -> Result<bool> {
        let email = email.trim();
        if email.is_empty() || !email.contains('@') {
            return Ok(false);
        }
        let conn = self.lock();
        let existing: Option<(i64, String)> = conn
            .query_row(
                "SELECT id, name FROM contacts WHERE email = ?1 COLLATE NOCASE",
                params![email],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match existing {
            Some((id, old_name)) => {
                conn.execute(
                    "UPDATE contacts SET hit_count = hit_count + 1, last_seen = MAX(last_seen, ?2), \
                       name = CASE WHEN ?3 = '' THEN name ELSE ?3 END \
                     WHERE id = ?1",
                    params![id, at, name.trim()],
                )?;
                let _ = old_name;
                Ok(false)
            }
            None => {
                conn.execute(
                    "INSERT INTO contacts(name, email, note, grp, source, hit_count, first_seen, \
                       last_seen, updated_at) VALUES (?1, ?2, '', '', 'auto', 1, ?3, ?3, ?3)",
                    params![name.trim(), email, at],
                )?;
                Ok(true)
            }
        }
    }

    /// 把自动收集的联系人转为正式联系人。
    pub fn promote_contact(&self, id: i64) -> Result<()> {
        self.lock().execute(
            "UPDATE contacts SET source = 'manual', updated_at = MAX(updated_at + 1, ?2) WHERE id = ?1",
            params![id, super::now()],
        )?;
        Ok(())
    }

    /// 停用/启用：停用后写信联想不再带出这个人，但来往统计照常累加。
    pub fn set_contact_enabled(&self, id: i64, enabled: bool) -> Result<()> {
        self.lock().execute(
            "UPDATE contacts SET enabled = ?2, updated_at = MAX(updated_at + 1, ?3) WHERE id = ?1",
            params![id, enabled, super::now()],
        )?;
        Ok(())
    }

    pub fn delete_contact(&self, id: i64) -> Result<()> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let row: Option<(String, i64)> = tx
            .query_row(
                "SELECT email, updated_at FROM contacts WHERE id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((email, old_updated)) = row {
            tx.execute("DELETE FROM contacts WHERE id = ?1", params![id])?;
            let key = email.trim().to_lowercase();
            if !key.is_empty() {
                crate::db::sync::record_tombstone(
                    &tx,
                    crate::db::sync::ENTITY_CONTACT,
                    &key,
                    super::bump(old_updated),
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// (通讯录里的数量, 自动收集的数量)
    pub fn contact_counts(&self) -> Result<(i64, i64)> {
        let conn = self.lock();
        let book: i64 = conn.query_row(
            "SELECT COUNT(*) FROM contacts WHERE source <> 'auto'",
            [],
            |r| r.get(0),
        )?;
        let auto: i64 = conn.query_row(
            "SELECT COUNT(*) FROM contacts WHERE source = 'auto'",
            [],
            |r| r.get(0),
        )?;
        Ok((book, auto))
    }

    pub fn all_contacts(&self) -> Result<Vec<Contact>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {COLS} FROM contacts ORDER BY source = 'manual' DESC, name, email"
        ))?;
        let rows = stmt
            .query_map([], row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// 备份恢复/多机合并：按邮箱对上，资料按 updated_at 取新，来源不降级。
    /// 来往统计只属于本机，远端带来的统计直接忽略（新记录记 0）。
    /// 返回是否新插入。
    pub fn restore_contact(&self, c: &Contact) -> Result<bool> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let key = c.email.trim().to_lowercase();
        if key.is_empty() {
            return Ok(false);
        }
        if let Some(at) = crate::db::sync::tombstone_at(&tx, crate::db::sync::ENTITY_CONTACT, &key)? {
            if at >= c.updated_at {
                return Ok(false);
            }
            crate::db::sync::clear_tombstone(&tx, crate::db::sync::ENTITY_CONTACT, &key)?;
        }
        let existing: Option<Contact> = tx
            .query_row(
                &format!("SELECT {COLS} FROM contacts WHERE email = ?1 COLLATE NOCASE"),
                params![key],
                row,
            )
            .optional()?;
        match existing {
            Some(local) => {
                let rank = |s: &str| match s {
                    "manual" => 3,
                    "import" => 2,
                    "auto" => 1,
                    _ => 0,
                };
                // 自动收集的联系人只更新统计，不能用更新的时间戳把别人手工补的备注/标签冲掉
                let take_remote =
                    c.updated_at > local.updated_at && rank(&c.source) >= rank(&local.source);
                let source = if rank(&c.source) > rank(&local.source) {
                    c.source.clone()
                } else {
                    local.source.clone()
                };
                let name = if take_remote { c.name.clone() } else { local.name.clone() };
                let note = if take_remote { c.note.clone() } else { local.note.clone() };
                let group = if take_remote { c.group.clone() } else { local.group.clone() };
                let enabled = if take_remote { c.enabled } else { local.enabled };
                let updated_at = if take_remote { c.updated_at } else { local.updated_at };
                tx.execute(
                    "UPDATE contacts SET name = ?2, note = ?3, grp = ?4, source = ?5, \
                       enabled = ?6, updated_at = ?7 \
                     WHERE id = ?1",
                    params![local.id, name, note, group, source, enabled, updated_at],
                )?;
                tx.commit()?;
                Ok(false)
            }
            None => {
                tx.execute(
                    "INSERT INTO contacts(name, email, note, grp, source, hit_count, first_seen, \
                       last_seen, enabled, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, 0, 0, 0, ?6, ?7)",
                    params![
                        c.name,
                        c.email,
                        c.note,
                        c.group,
                        c.source,
                        c.enabled,
                        c.updated_at
                    ],
                )?;
                tx.commit()?;
                Ok(true)
            }
        }
    }

    /// 按邮箱批量查，给写信自动补全用。停用的联系人不出现在联想里。
    pub fn find_contacts(&self, q: &str, limit: i64) -> Result<Vec<Contact>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {COLS} FROM contacts \
             WHERE enabled AND (name LIKE ?1 OR email LIKE ?1) \
             ORDER BY source = 'manual' DESC, hit_count DESC, name LIMIT ?2"
        ))?;
        let rows = stmt
            .query_map(params![format!("%{}%", q.trim()), limit], row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// 只改标签，别的不动（AI 批量分类用）。邮箱没见过返回 Ok(false)。
    /// 传空串表示清除标签。
    pub fn set_contact_group_by_email(&self, email: &str, group: &str) -> Result<bool> {
        let n = self.lock().execute(
            "UPDATE contacts SET grp = ?2, updated_at = MAX(updated_at + 1, ?3) WHERE email = ?1 COLLATE NOCASE",
            params![email.trim(), group.trim(), super::now()],
        )?;
        Ok(n > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upsert_merge_and_touch() {
        let store = Store::open_memory().unwrap();
        let a = store
            .upsert_contact(
                &ContactInput {
                    name: "张三".into(),
                    email: "Zhang@x.com".into(),
                    note: "采购".into(),
                    group: String::new(),
                    id: None,
                },
                "manual",
            )
            .unwrap();
        assert_eq!(a.source, "manual");
        let b = store
            .upsert_contact(
                &ContactInput {
                    name: String::new(),
                    email: "zhang@x.com".into(),
                    note: "采购部".into(),
                    group: String::new(),
                    id: None,
                },
                "import",
            )
            .unwrap();
        assert_eq!(b.id, a.id);
        assert_eq!(b.name, "张三");
        assert_eq!(b.note, "采购部");
        assert_eq!(b.source, "manual");

        assert!(store.touch_sender("li@x.com", "李四", 100).unwrap());
        assert!(!store.touch_sender("LI@x.com", "", 200).unwrap());
        let c = store.contact_by_email("li@x.com").unwrap().unwrap();
        assert_eq!(c.hit_count, 2);
        assert_eq!(c.source, "auto");
        assert_eq!(store.contact_counts().unwrap(), (1, 1));

        let found = store.find_contacts("李", 10).unwrap();
        assert_eq!(found.len(), 1);

        // 停用的联系人不再进联想，但列表和统计照旧
        store.set_contact_enabled(found[0].id, false).unwrap();
        assert!(!store.get_contact(found[0].id).unwrap().enabled);
        assert!(store.find_contacts("李", 10).unwrap().is_empty());
        assert_eq!(store.contact_counts().unwrap(), (1, 1));
        assert_eq!(store.list_contacts(Some("李"), None).unwrap().len(), 1);
        store.set_contact_enabled(found[0].id, true).unwrap();
        assert_eq!(store.find_contacts("李", 10).unwrap().len(), 1);
    }
}
