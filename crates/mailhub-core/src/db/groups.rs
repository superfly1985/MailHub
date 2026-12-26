use rusqlite::{params, OptionalExtension};

use crate::db::Store;
use crate::error::*;
use crate::model::{GroupMember, MailGroup, MailGroupInput};

fn member_row(r: &rusqlite::Row) -> rusqlite::Result<GroupMember> {
    Ok(GroupMember { email: r.get(0)?, name: r.get(1)? })
}

impl Store {
    /// 成员表按 email 主键去重（NOCASE），同一个人只出现一次
    pub fn list_groups(&self) -> Result<Vec<MailGroup>> {
        let conn = self.lock();
        let mut stmt = conn.prepare("SELECT id, name, created_at, updated_at FROM mail_groups ORDER BY name")?;
        let mut groups = stmt
            .query_map([], |r| {
                Ok(MailGroup {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    members: Vec::new(),
                    created_at: r.get(2)?,
                    updated_at: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut mstmt = conn.prepare("SELECT email, name FROM mail_group_members WHERE group_id = ?1 ORDER BY rowid")?;
        for g in &mut groups {
            g.members = mstmt.query_map(params![g.id], member_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        }
        Ok(groups)
    }

    pub fn get_group(&self, id: &str) -> Result<MailGroup> {
        self.list_groups()?
            .into_iter()
            .find(|g| g.id == id)
            .ok_or_else(|| Error::general(format!("邮件组不存在: {id}")))
    }

    pub fn group_by_name(&self, name: &str) -> Result<Option<MailGroup>> {
        Ok(self.list_groups()?.into_iter().find(|g| g.name.eq_ignore_ascii_case(name)))
    }

    /// 新建/更新。名字全局唯一（跨设备合并按名字对上）；成员按邮箱去重、丢掉空邮箱。
    pub fn save_group(&self, input: &MailGroupInput) -> Result<MailGroup> {
        let name = input.name.trim().to_string();
        if name.is_empty() {
            return Err(Error::general("请填写邮件组名称"));
        }
        let id = {
            let mut conn = self.lock();
            let by_name: Option<String> = conn
                .query_row("SELECT id FROM mail_groups WHERE name = ?1", params![&name], |r| r.get(0))
                .optional()?;
            let tx = conn.transaction()?;
            let (id, created_at) = match input.id.as_deref() {
                Some(id) => {
                    if let Some(other) = &by_name {
                        if other != id {
                            return Err(Error::general(format!("已有同名邮件组「{name}」")));
                        }
                    }
                    let created: i64 = tx
                        .query_row("SELECT created_at FROM mail_groups WHERE id = ?1", params![id], |r| r.get(0))
                        .optional()?
                        .ok_or_else(|| Error::general(format!("邮件组不存在: {id}")))?;
                    (id.to_string(), created)
                }
                None => {
                    if by_name.is_some() {
                        return Err(Error::general(format!("已有同名邮件组「{name}」")));
                    }
                    (uuid::Uuid::new_v4().simple().to_string(), super::now())
                }
            };
            let now = super::now();
            tx.execute(
                "INSERT INTO mail_groups(id, name, created_at, updated_at) VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT(id) DO UPDATE SET name = ?2, updated_at = ?4",
                params![&id, &name, &created_at, &now],
            )?;
            tx.execute("DELETE FROM mail_group_members WHERE group_id = ?1", params![&id])?;
            let mut seen = std::collections::HashSet::new();
            for m in &input.members {
                let email = m.email.trim().to_string();
                if email.is_empty() || !email.contains('@') || !seen.insert(email.to_ascii_lowercase()) {
                    continue;
                }
                tx.execute(
                    "INSERT OR IGNORE INTO mail_group_members(group_id, email, name) VALUES (?1, ?2, ?3)",
                    params![&id, &email, m.name.trim()],
                )?;
            }
            tx.commit()?;
            // 连接锁在这个块结束才释放，读回结果要放到块外，不然 get_group 再拿锁就死锁
            id
        };
        self.get_group(&id)
    }

    pub fn delete_group(&self, id: &str) -> Result<()> {
        // foreign_keys 已开，成员跟着 CASCADE
        self.lock()
            .execute("DELETE FROM mail_groups WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// 备份恢复/多机合并：同名组就并成员进去（跨设备是并集语义，删除不传播），
    /// 没见过的整组插入（沿用备份里的 id 和时间）。返回是否新插入。
    pub fn restore_group(&self, g: &MailGroup) -> Result<bool> {
        let conn = self.lock();
        let existing: Option<String> = conn
            .query_row("SELECT id FROM mail_groups WHERE name = ?1", params![&g.name], |r| r.get(0))
            .optional()?;
        let valid = |m: &GroupMember| {
            let email = m.email.trim();
            !email.is_empty() && email.contains('@')
        };
        match existing {
            Some(id) => {
                let mut merged = false;
                for m in &g.members {
                    if !valid(m) {
                        continue;
                    }
                    let n = conn.execute(
                        "INSERT OR IGNORE INTO mail_group_members(group_id, email, name) VALUES (?1, ?2, ?3)",
                        params![&id, m.email.trim(), m.name.trim()],
                    )?;
                    merged = merged || n > 0;
                }
                if merged {
                    conn.execute("UPDATE mail_groups SET updated_at = ?2 WHERE id = ?1", params![&id, super::now()])?;
                }
                Ok(false)
            }
            None => {
                conn.execute(
                    "INSERT INTO mail_groups(id, name, created_at, updated_at) VALUES (?1, ?2, ?3, ?4)",
                    params![&g.id, &g.name, &g.created_at, &g.updated_at],
                )?;
                for m in &g.members {
                    if !valid(m) {
                        continue;
                    }
                    conn.execute(
                        "INSERT OR IGNORE INTO mail_group_members(group_id, email, name) VALUES (?1, ?2, ?3)",
                        params![&g.id, m.email.trim(), m.name.trim()],
                    )?;
                }
                Ok(true)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(name: &str, members: &[(&str, &str)]) -> MailGroupInput {
        MailGroupInput {
            id: None,
            name: name.into(),
            members: members
                .iter()
                .map(|(e, n)| GroupMember { email: e.to_string(), name: n.to_string() })
                .collect(),
        }
    }

    #[test]
    fn save_list_delete_roundtrip() {
        let store = Store::open_memory().unwrap();
        let g = store
            .save_group(&group("客户", &[("a@x.com", "阿一"), ("b@x.com", "阿二"), ("b@X.COM", "")]))
            .unwrap();
        assert_eq!(g.members.len(), 2, "同邮箱大小写不同也要去重");
        assert_eq!(g.members[0].name, "阿一");

        let err = store.save_group(&group("客户", &[("c@x.com", "")])).unwrap_err();
        assert!(err.to_string().contains("同名"), "{err}");

        let renamed = store.save_group(&MailGroupInput {
            id: Some(g.id.clone()),
            name: "重点客户".into(),
            members: vec![GroupMember { email: "a@x.com".into(), name: "".into() }],
        });
        assert!(renamed.is_ok());
        assert_eq!(store.list_groups().unwrap()[0].members.len(), 1);

        store.delete_group(&g.id).unwrap();
        assert!(store.list_groups().unwrap().is_empty());
        assert!(store.save_group(&group("", &[])).is_err(), "空名字要被拒");
    }

    #[test]
    fn restore_merges_by_name() {
        let store = Store::open_memory().unwrap();
        let local = store.save_group(&group("客户", &[("a@x.com", "")])).unwrap();
        // 同名组从另一台设备过来：成员并进去，不建重复组
        let remote = MailGroup {
            id: "other-device-id".into(),
            name: "客户".into(),
            members: vec![
                GroupMember { email: "a@x.com".into(), name: "".into() },
                GroupMember { email: "b@x.com".into(), name: "阿二".into() },
            ],
            created_at: 1,
            updated_at: 1,
        };
        assert!(!store.restore_group(&remote).unwrap());
        let merged = store.group_by_name("客户").unwrap().unwrap();
        assert_eq!(merged.id, local.id);
        assert_eq!(merged.members.len(), 2);

        // 名字没见过的整组进来
        let fresh = MailGroup {
            id: "fresh".into(),
            name: "供应商".into(),
            members: vec![GroupMember { email: "c@x.com".into(), name: "".into() }],
            created_at: 2,
            updated_at: 2,
        };
        assert!(store.restore_group(&fresh).unwrap());
        assert_eq!(store.list_groups().unwrap().len(), 2);
    }
}
