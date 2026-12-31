//! 本地虚拟文件夹：只在本机给邮件归类，不映射到 IMAP 文件夹。

use std::collections::HashSet;

use rusqlite::{params, OptionalExtension, Row};

use crate::db::Store;
use crate::error::*;
use crate::model::{LocalFolder, LocalFolderInput};

const LOCAL_FOLDER_SELECT: &str = "SELECT lf.id, lf.name, lf.parent_id, lf.created_at, \
    (SELECT COUNT(DISTINCT mlf.message_id) FROM message_local_folders mlf WHERE mlf.folder_id = lf.id) \
    FROM local_folders lf";

fn local_folder_row(r: &Row) -> rusqlite::Result<LocalFolder> {
    Ok(LocalFolder {
        id: r.get(0)?,
        name: r.get(1)?,
        parent_id: r.get(2)?,
        created_at: r.get(3)?,
        message_count: r.get(4)?,
    })
}

fn get_local_folder_conn(conn: &rusqlite::Connection, id: i64) -> Result<LocalFolder> {
    conn.query_row(
        &format!("{LOCAL_FOLDER_SELECT} WHERE lf.id = ?1"),
        params![id],
        local_folder_row,
    )
    .optional()?
    .ok_or_else(|| Error::NotFound(format!("本地文件夹不存在: {id}")))
}

/// 从 `parent_id` 往上走，判断 `folder_id` 是否出现在祖先链上（防把父级设成自己或自己的后代）
fn creates_cycle(
    conn: &rusqlite::Connection,
    folder_id: i64,
    parent_id: Option<i64>,
) -> Result<bool> {
    let mut cursor = parent_id;
    let mut seen = HashSet::new();
    while let Some(id) = cursor {
        if id == folder_id {
            return Ok(true);
        }
        // 数据库里已有环时也别死循环
        if !seen.insert(id) {
            return Ok(true);
        }
        cursor = conn
            .query_row(
                "SELECT parent_id FROM local_folders WHERE id = ?1",
                params![id],
                |r| r.get::<_, Option<i64>>(0),
            )
            .optional()?
            .flatten();
    }
    Ok(false)
}

impl Store {
    pub fn list_local_folders(&self) -> Result<Vec<LocalFolder>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!("{LOCAL_FOLDER_SELECT} ORDER BY lf.id"))?;
        let rows = stmt
            .query_map([], local_folder_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn get_local_folder(&self, id: i64) -> Result<LocalFolder> {
        let conn = self.lock();
        get_local_folder_conn(&conn, id)
    }

    /// 新建或更新。名字去空白后不能为空；同一父级下名字不能重复（忽略大小写）。
    pub fn save_local_folder(&self, input: &LocalFolderInput) -> Result<LocalFolder> {
        let name = input.name.trim().to_string();
        if name.is_empty() {
            return Err(Error::config("请填写文件夹名称"));
        }
        let id = {
            let mut conn = self.lock();
            let tx = conn.transaction()?;

            if let Some(id) = input.id {
                let exists: Option<i64> = tx
                    .query_row("SELECT id FROM local_folders WHERE id = ?1", params![id], |r| r.get(0))
                    .optional()?;
                if exists.is_none() {
                    return Err(Error::NotFound(format!("本地文件夹不存在: {id}")));
                }
            }
            if let Some(parent_id) = input.parent_id {
                let exists: Option<i64> = tx
                    .query_row(
                        "SELECT id FROM local_folders WHERE id = ?1",
                        params![parent_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if exists.is_none() {
                    return Err(Error::config("上级文件夹不存在"));
                }
                if let Some(id) = input.id {
                    if creates_cycle(&tx, id, Some(parent_id))? {
                        return Err(Error::config("不能把文件夹放进它自己或它的子文件夹里"));
                    }
                }
            }

            // 同级重名检查用 Rust 做大小写折叠，SQLite 的 lower 只认 ASCII
            let lower = name.to_lowercase();
            let siblings: Vec<(i64, String)> = {
                let mut stmt = tx.prepare(
                    "SELECT id, name FROM local_folders WHERE parent_id IS ?1",
                )?;
                let rows = stmt
                    .query_map(params![input.parent_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                rows
            };
            for (sid, sname) in siblings {
                if input.id == Some(sid) {
                    continue;
                }
                if sname.trim().to_lowercase() == lower {
                    return Err(Error::config(format!("同一层已有同名文件夹「{name}」")));
                }
            }

            let now = super::now();
            let id = match input.id {
                Some(id) => {
                    let old_updated: i64 = tx.query_row(
                        "SELECT updated_at FROM local_folders WHERE id = ?1",
                        params![id],
                        |r| r.get(0),
                    )?;
                    tx.execute(
                        "UPDATE local_folders SET name = ?2, parent_id = ?3, updated_at = ?4 WHERE id = ?1",
                        params![id, name, input.parent_id, super::bump(old_updated)],
                    )?;
                    id
                }
                None => {
                    tx.execute(
                        "INSERT INTO local_folders(name, parent_id, created_at, sync_id, updated_at) \
                         VALUES (?1, ?2, ?3, ?4, ?3)",
                        params![
                            name,
                            input.parent_id,
                            now,
                            uuid::Uuid::new_v4().simple().to_string()
                        ],
                    )?;
                    tx.last_insert_rowid()
                }
            };
            // 事务必须提交，不然上面的写入会在离开作用域时回滚
            tx.commit()?;
            id
        };
        // 连接锁必须在这个块外释放，get_local_folder 再拿锁
        self.get_local_folder(id)
    }

    /// 删文件夹：子文件夹、归类关系跟着外键级联删掉，邮件本身不动；
    /// 同时把所有规则里的这个文件夹 id 删掉。
    pub fn delete_local_folder(&self, id: i64) -> Result<()> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;

        let removed: Vec<(i64, String, i64)> = {
            let mut stmt = tx.prepare(
                "WITH RECURSIVE subtree(id) AS ( \
                   SELECT ?1 \
                   UNION ALL \
                   SELECT lf.id FROM local_folders lf JOIN subtree s ON lf.parent_id = s.id \
                 ) SELECT lf.id, lf.sync_id, lf.updated_at FROM local_folders lf JOIN subtree s ON lf.id = s.id",
            )?;
            let rows = stmt
                .query_map(params![id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        };
        let removed_ids: Vec<i64> = removed.iter().map(|r| r.0).collect();
        let max_updated = removed.iter().map(|r| r.2).max().unwrap_or(0);
        let tombstone_at = super::bump(max_updated);
        for (_, sync_id, _) in &removed {
            if !sync_id.is_empty() {
                crate::db::sync::record_tombstone(
                    &tx,
                    crate::db::sync::ENTITY_FOLDER,
                    sync_id,
                    tombstone_at,
                )?;
            }
        }

        // 外键 already ON；删父级会级联删子文件夹和 message_local_folders，但不会删 messages
        tx.execute("DELETE FROM local_folders WHERE id = ?1", params![id])?;

        let rules: Vec<(i64, String, i64)> = {
            let mut stmt = tx.prepare("SELECT id, folder_ids, updated_at FROM rules")?;
            let rows = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        };
        for (rule_id, raw, old_updated) in rules {
            let mut folder_ids: Vec<i64> = serde_json::from_str(&raw).unwrap_or_default();
            let before = folder_ids.len();
            folder_ids.retain(|fid| !removed_ids.contains(fid));
            if folder_ids.len() != before {
                tx.execute(
                    "UPDATE rules SET folder_ids = ?2, updated_at = ?3 WHERE id = ?1",
                    params![
                        rule_id,
                        serde_json::to_string(&folder_ids)?,
                        super::bump(old_updated)
                    ],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// 手动把一批邮件加入/移出某个本地文件夹。返回实际新增或删除的归类关系数。
    /// 邮件 id 或文件夹不存在时在改动任何数据前就报错。
    pub fn set_local_folders(&self, ids: &[i64], folder_id: i64, add: bool) -> Result<usize> {
        let mut seen = HashSet::with_capacity(ids.len());
        let ids: Vec<i64> = ids.iter().copied().filter(|id| seen.insert(*id)).collect();
        let mut conn = self.lock();
        let tx = conn.transaction()?;

        let folder_exists: Option<i64> = tx
            .query_row(
                "SELECT id FROM local_folders WHERE id = ?1",
                params![folder_id],
                |r| r.get(0),
            )
            .optional()?;
        if folder_exists.is_none() {
            return Err(Error::NotFound(format!("本地文件夹不存在: {folder_id}")));
        }
        for id in &ids {
            let exists: Option<i64> = tx
                .query_row("SELECT id FROM messages WHERE id = ?1", params![id], |r| r.get(0))
                .optional()?;
            if exists.is_none() {
                return Err(Error::NotFound(format!("邮件不存在: {id}")));
            }
        }

        let now = super::now();
        let mut affected = 0usize;
        for id in &ids {
            let changed = if add {
                let n = tx.execute(
                    "INSERT OR IGNORE INTO message_local_folders(message_id, folder_id, source, added_at) \
                     VALUES (?1, ?2, 'manual', ?3)",
                    params![id, folder_id, now],
                )?;
                if n > 0 {
                    crate::db::sync::clear_link_tombstone(&tx, *id, folder_id)?;
                }
                n
            } else {
                let added_at: Option<i64> = tx
                    .query_row(
                        "SELECT added_at FROM message_local_folders WHERE message_id = ?1 AND folder_id = ?2",
                        params![id, folder_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                let n = tx.execute(
                    "DELETE FROM message_local_folders WHERE message_id = ?1 AND folder_id = ?2",
                    params![id, folder_id],
                )?;
                if n > 0 {
                    let at = super::bump(added_at.unwrap_or(0));
                    crate::db::sync::record_link_tombstone(&tx, *id, folder_id, at)?;
                }
                n
            };
            affected += changed;
        }
        tx.commit()?;
        Ok(affected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::address::Addr;
    use crate::db::testutil::account;
    use crate::db::NewMessage;
    use crate::model::FolderRole;

    fn setup() -> (Store, i64) {
        let store = Store::open_memory().unwrap();
        store.insert_account(&account()).unwrap();
        let inbox = store
            .upsert_folder("a1", "INBOX", "INBOX", FolderRole::Inbox, "/", 0)
            .unwrap();
        (store, inbox)
    }

    fn add_msg(store: &Store, folder_id: i64, uid: u32, subject: &str) -> i64 {
        store
            .upsert_message(&NewMessage {
                account_id: "a1".into(),
                folder_id,
                uid: Some(uid),
                message_id: Some(format!("<{uid}@x>")),
                subject: subject.into(),
                from: Addr::new("张三", "a@b.com"),
                to: vec![Addr::email_only("me@163.com")],
                date: uid as i64,
                unread: true,
                ..Default::default()
            })
            .unwrap()
            .0
    }

    #[test]
    fn folder_crud_hierarchy_and_counts() {
        let (store, inbox) = setup();
        let root = store
            .save_local_folder(&LocalFolderInput {
                id: None,
                name: "  工作  ".into(),
                parent_id: None,
            })
            .unwrap();
        assert_eq!(root.name, "工作");
        assert_eq!(root.message_count, 0);
        let child = store
            .save_local_folder(&LocalFolderInput {
                id: None,
                name: "项目".into(),
                parent_id: Some(root.id),
            })
            .unwrap();
        assert_eq!(child.parent_id, Some(root.id));

        // 同级忽略大小写重名
        let err = store
            .save_local_folder(&LocalFolderInput {
                id: None,
                name: "项目".into(),
                parent_id: Some(root.id),
            })
            .unwrap_err();
        assert!(err.to_string().contains("同名"), "{err}");
        let upper = store
            .save_local_folder(&LocalFolderInput {
                id: None,
                name: "Work".into(),
                parent_id: None,
            })
            .unwrap();
        assert!(store
            .save_local_folder(&LocalFolderInput {
                id: None,
                name: "work".into(),
                parent_id: None,
            })
            .is_err());
        // 不同父级可以同名
        assert!(store
            .save_local_folder(&LocalFolderInput {
                id: None,
                name: "Work".into(),
                parent_id: Some(root.id),
            })
            .is_ok());
        assert!(store
            .save_local_folder(&LocalFolderInput {
                id: None,
                name: "   ".into(),
                parent_id: None,
            })
            .is_err());

        // 不能挂到自己或后代下面
        assert!(store
            .save_local_folder(&LocalFolderInput {
                id: Some(root.id),
                name: "工作".into(),
                parent_id: Some(root.id),
            })
            .is_err());
        assert!(store
            .save_local_folder(&LocalFolderInput {
                id: Some(root.id),
                name: "工作".into(),
                parent_id: Some(child.id),
            })
            .is_err());
        // 父级必须存在
        assert!(store
            .save_local_folder(&LocalFolderInput {
                id: None,
                name: "孤儿".into(),
                parent_id: Some(999_999),
            })
            .is_err());

        let m1 = add_msg(&store, inbox, 1, "一");
        let m2 = add_msg(&store, inbox, 2, "二");
        assert_eq!(store.set_local_folders(&[m1, m2, m1], root.id, true).unwrap(), 2);
        assert_eq!(store.set_local_folders(&[m1], root.id, true).unwrap(), 0);
        let list = store.list_local_folders().unwrap();
        let got = list.iter().find(|f| f.id == root.id).unwrap();
        assert_eq!(got.message_count, 2);
        assert_eq!(list.iter().find(|f| f.id == upper.id).unwrap().message_count, 0);

        // 更新改父级和名字，created_at 不变
        let updated = store
            .save_local_folder(&LocalFolderInput {
                id: Some(child.id),
                name: "项目A".into(),
                parent_id: Some(upper.id),
            })
            .unwrap();
        assert_eq!(updated.name, "项目A");
        assert_eq!(updated.parent_id, Some(upper.id));
        assert_eq!(updated.created_at, child.created_at);
    }

    #[test]
    fn deleting_folder_cascades_memberships_and_children_not_messages() {
        let (store, inbox) = setup();
        let root = store
            .save_local_folder(&LocalFolderInput {
                id: None,
                name: "项目".into(),
                parent_id: None,
            })
            .unwrap();
        let child = store
            .save_local_folder(&LocalFolderInput {
                id: None,
                name: "子".into(),
                parent_id: Some(root.id),
            })
            .unwrap();
        let m1 = add_msg(&store, inbox, 1, "一");
        let m2 = add_msg(&store, inbox, 2, "二");
        store.set_local_folders(&[m1, m2], root.id, true).unwrap();
        store.set_local_folders(&[m1], child.id, true).unwrap();

        // 规则里引用父级和子级
        let rule = store
            .save_rule(&crate::model::LocalRuleInput {
                id: None,
                name: "全部".into(),
                enabled: true,
                conditions: crate::model::RuleConditions {
                    subject: "一".into(),
                    ..Default::default()
                },
                folder_ids: vec![root.id, child.id],
            })
            .unwrap();

        store.delete_local_folder(root.id).unwrap();
        // 文件夹和子文件夹都没了，归类关系级联清掉，但邮件还在
        assert!(store.list_local_folders().unwrap().is_empty());
        assert_eq!(store.get_summary(m1).unwrap().id, m1);
        assert_eq!(store.get_summary(m2).unwrap().id, m2);
        let left: i64 = store
            .lock()
            .query_row("SELECT COUNT(*) FROM message_local_folders", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
        // 规则还在，但删掉的文件夹 id 从 folder_ids 里移除了
        let saved = store.get_rule(rule.id).unwrap();
        assert!(saved.folder_ids.is_empty());
        assert_eq!(saved.conditions.subject, "一");
    }

    #[test]
    fn set_local_folders_validates_before_mutation() {
        let (store, inbox) = setup();
        let folder = store
            .save_local_folder(&LocalFolderInput {
                id: None,
                name: "重要".into(),
                parent_id: None,
            })
            .unwrap();
        let m1 = add_msg(&store, inbox, 1, "一");
        let err = store.set_local_folders(&[m1, 999_999], folder.id, true).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::NotFound);
        assert_eq!(store.list_local_folders().unwrap()[0].message_count, 0);
        assert!(store.set_local_folders(&[m1], 999_999, true).is_err());
        assert_eq!(
            store.set_local_folders(&[m1, m1], folder.id, true).unwrap(),
            1,
            "重复 id 只算一次"
        );
        assert_eq!(store.set_local_folders(&[m1, m1], folder.id, false).unwrap(), 1);
        assert_eq!(store.set_local_folders(&[m1], folder.id, false).unwrap(), 0);
    }
}
