use rusqlite::{params, OptionalExtension, Row};

use crate::error::*;
use crate::db::Store;
use crate::model::{Folder, FolderRole};

/// 同步线程需要的文件夹状态（API 层的 `Folder` 不暴露这些）。
#[derive(Debug, Clone)]
pub struct FolderSyncState {
    pub id: i64,
    pub name: String,
    pub display_name: String,
    pub role: FolderRole,
    pub uid_validity: Option<u32>,
    pub uid_next: Option<u32>,
    pub last_uid: u32,
    pub synced: bool,
}

const FOLDER_COLS: &str = "id, account_id, name, display_name, role, delimiter";

fn folder_row(r: &Row) -> rusqlite::Result<Folder> {
    Ok(Folder {
        id: r.get(0)?,
        account_id: r.get(1)?,
        name: r.get(2)?,
        display_name: r.get(3)?,
        role: FolderRole::parse(&r.get::<_, String>(4)?),
        delimiter: r.get(5)?,
        total: 0,
        unread: 0,
    })
}

/// 识别特殊文件夹：优先看服务器给的用途标记（`\Sent` 等），再按名字猜。
pub fn infer_role(name: &str, display: &str, attrs: &[&str], delimiter: &str) -> FolderRole {
    for attr in attrs {
        match attr.to_ascii_lowercase().as_str() {
            "\\inbox" => return FolderRole::Inbox,
            "\\sent" => return FolderRole::Sent,
            "\\drafts" => return FolderRole::Drafts,
            "\\trash" => return FolderRole::Trash,
            "\\junk" => return FolderRole::Junk,
            "\\archive" => return FolderRole::Archive,
            _ => {}
        }
    }
    if name.eq_ignore_ascii_case("INBOX") || display.eq_ignore_ascii_case("inbox") {
        return FolderRole::Inbox;
    }
    let lower = display.to_lowercase();
    let leaf: &str = match lower.rsplit(delimiter).next() {
        Some(l) if !l.is_empty() => l,
        _ => lower.as_str(),
    };
    let leaf = leaf.trim();
    match leaf {
        "sent" | "sent messages" | "sent items" | "sent mail" | "outbox" | "已发送" | "已发送邮件" | "发件箱" => {
            FolderRole::Sent
        }
        "drafts" | "draft" | "草稿箱" | "草稿" => FolderRole::Drafts,
        "trash" | "deleted messages" | "deleted items" | "deleted" | "已删除" | "已删除邮件" | "垃圾箱" => {
            FolderRole::Trash
        }
        "junk" | "junk e-mail" | "junk email" | "spam" | "bulk mail" | "垃圾邮件" | "垃圾邮件夹" => FolderRole::Junk,
        "archive" | "archives" | "archived" | "all mail" | "归档" | "存档" => FolderRole::Archive,
        _ => FolderRole::Other,
    }
}

impl Store {
    pub fn upsert_folder(
        &self,
        account_id: &str,
        name: &str,
        display_name: &str,
        role: FolderRole,
        delimiter: &str,
        sort: i32,
    ) -> Result<i64> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO folders(account_id, name, display_name, role, delimiter, sort) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
             ON CONFLICT(account_id, name) DO UPDATE SET \
               display_name = excluded.display_name, role = excluded.role, sort = excluded.sort",
            params![account_id, name, display_name, role.as_str(), delimiter, sort],
        )?;
        let id: i64 = conn.query_row(
            "SELECT id FROM folders WHERE account_id = ?1 AND name = ?2",
            params![account_id, name],
            |r| r.get(0),
        )?;
        Ok(id)
    }

    pub fn list_folders(&self, account_id: &str) -> Result<Vec<Folder>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {FOLDER_COLS} FROM folders WHERE account_id = ?1 ORDER BY sort, display_name"
        ))?;
        let mut rows = stmt
            .query_map(params![account_id], folder_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for f in &mut rows {
            let (total, unread) = folder_counts(&conn, f.id)?;
            f.total = total;
            f.unread = unread;
        }
        Ok(rows)
    }

    pub fn list_folder_states(&self, account_id: &str) -> Result<Vec<FolderSyncState>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, name, display_name, role, uid_validity, uid_next, last_uid, synced \
             FROM folders WHERE account_id = ?1 ORDER BY sort, display_name",
        )?;
        let rows = stmt
            .query_map(params![account_id], |r| {
                Ok(FolderSyncState {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    display_name: r.get(2)?,
                    role: FolderRole::parse(&r.get::<_, String>(3)?),
                    uid_validity: r.get(4)?,
                    uid_next: r.get(5)?,
                    last_uid: r.get::<_, i64>(6)?.max(0) as u32,
                    synced: r.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn get_folder(&self, id: i64) -> Result<Folder> {
        let conn = self.lock();
        conn.query_row(
            &format!("SELECT {FOLDER_COLS} FROM folders WHERE id = ?1"),
            params![id],
            folder_row,
        )
        .optional()?
        .ok_or_else(|| Error::general(format!("文件夹不存在: {id}")))
    }

    pub fn folder_by_role(&self, account_id: &str, role: FolderRole) -> Result<Option<Folder>> {
        let conn = self.lock();
        Ok(conn
            .query_row(
                &format!(
                    "SELECT {FOLDER_COLS} FROM folders WHERE account_id = ?1 AND role = ?2 LIMIT 1"
                ),
                params![account_id, role.as_str()],
                folder_row,
            )
            .optional()?)
    }

    pub fn folder_by_name(&self, account_id: &str, name: &str) -> Result<Option<Folder>> {
        let conn = self.lock();
        Ok(conn
            .query_row(
                &format!("SELECT {FOLDER_COLS} FROM folders WHERE account_id = ?1 AND name = ?2"),
                params![account_id, name],
                folder_row,
            )
            .optional()?)
    }

    /// 服务器上已经没有的文件夹从本地删掉（里面的邮件缓存一并清除）。
    pub fn remove_missing_folders(&self, account_id: &str, keep: &[String]) -> Result<usize> {
        let conn = self.lock();
        let existing: Vec<(i64, String)> = {
            let mut stmt =
                conn.prepare("SELECT id, name FROM folders WHERE account_id = ?1")?;
            let rows = stmt
                .query_map(params![account_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        };
        let mut removed = 0;
        for (id, name) in existing {
            if !keep.iter().any(|k| *k == name) {
                conn.execute("DELETE FROM folders WHERE id = ?1", params![id])?;
                removed += 1;
            }
        }
        Ok(removed)
    }

    pub fn set_folder_sync(
        &self,
        id: i64,
        uid_validity: u32,
        uid_next: u32,
        synced: bool,
    ) -> Result<()> {
        self.lock().execute(
            "UPDATE folders SET uid_validity = ?2, uid_next = ?3, synced = ?4, last_synced = ?5 \
             WHERE id = ?1",
            params![id, uid_validity, uid_next, synced, super::now()],
        )?;
        Ok(())
    }

    pub fn set_last_uid(&self, id: i64, last_uid: u32) -> Result<()> {
        self.lock().execute(
            "UPDATE folders SET last_uid = MAX(last_uid, ?2) WHERE id = ?1",
            params![id, last_uid],
        )?;
        Ok(())
    }

    /// UIDVALIDITY 变了意味着服务器重建了信箱，本地缓存必须整文件夹重来。
    pub fn clear_folder_messages(&self, id: i64) -> Result<usize> {
        let n = self
            .lock()
            .execute("DELETE FROM messages WHERE folder_id = ?1", params![id])?;
        Ok(n)
    }
}

fn folder_counts(conn: &rusqlite::Connection, folder_id: i64) -> Result<(i64, i64)> {
    let (total, unread): (i64, i64) = conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(unread), 0) FROM messages WHERE folder_id = ?1",
        params![folder_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok((total, unread))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn infers_roles_from_names() {
        assert_eq!(infer_role("INBOX", "INBOX", &[], "/"), FolderRole::Inbox);
        assert_eq!(infer_role("&XfJT0ZAB-", "已发送", &[], "/"), FolderRole::Sent);
        assert_eq!(infer_role("Sent Messages", "Sent Messages", &[], "/"), FolderRole::Sent);
        assert_eq!(infer_role("Drafts", "Drafts", &[], "/"), FolderRole::Drafts);
        assert_eq!(infer_role("Deleted Messages", "Deleted Messages", &[], "/"), FolderRole::Trash);
        assert_eq!(infer_role("Junk", "Junk", &[], "/"), FolderRole::Junk);
        assert_eq!(infer_role("INBOX/Archive", "Archive", &[], "/"), FolderRole::Archive);
        assert_eq!(infer_role("Other", "其他文件夹", &[], "/"), FolderRole::Other);
        assert_eq!(infer_role("x", "x", &["\\Sent"], "/"), FolderRole::Sent);
    }
}
