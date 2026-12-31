//! 跨设备同步用的本地数据：同步 ID、删除墓碑、归类关系和合并恢复。
//! 邮件正文/缓存、草稿仍然只在本机。

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};

use crate::db::Store;
use crate::error::*;
use crate::model::{SyncLocalFolder, SyncLocalLink, SyncRule, SyncTombstone};

pub(crate) const ENTITY_FOLDER: &str = "local_folder";
pub(crate) const ENTITY_RULE: &str = "rule";
pub(crate) const ENTITY_CONTACT: &str = "contact";
pub(crate) const ENTITY_GROUP: &str = "group";
pub(crate) const ENTITY_LINK: &str = "local_link";

pub(crate) fn tombstone_at(conn: &Connection, entity: &str, sync_id: &str) -> Result<Option<i64>> {
    Ok(conn
        .query_row(
            "SELECT deleted_at FROM sync_tombstones WHERE entity = ?1 AND sync_id = ?2",
            params![entity, sync_id],
            |r| r.get(0),
        )
        .optional()?)
}

pub(crate) fn record_tombstone(conn: &Connection, entity: &str, sync_id: &str, at: i64) -> Result<()> {
    conn.execute(
        "INSERT INTO sync_tombstones(entity, sync_id, deleted_at) VALUES (?1, ?2, ?3) \
         ON CONFLICT(entity, sync_id) DO UPDATE SET deleted_at = MAX(deleted_at, excluded.deleted_at)",
        params![entity, sync_id, at],
    )?;
    Ok(())
}

pub(crate) fn clear_tombstone(conn: &Connection, entity: &str, sync_id: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM sync_tombstones WHERE entity = ?1 AND sync_id = ?2",
        params![entity, sync_id],
    )?;
    Ok(())
}

pub(crate) fn make_link_key(account_email: &str, normalized_mid: &str, folder_sync_id: &str) -> String {
    format!("{}|{}|{}", account_email.trim().to_lowercase(), normalized_mid, folder_sync_id)
}

pub(crate) fn local_link_key(
    conn: &Connection,
    message_id: i64,
    folder_id: i64,
) -> Result<Option<String>> {
    let row: Option<(String, String, String)> = conn
        .query_row(
            "SELECT a.email, m.message_id, lf.sync_id FROM messages m \
             JOIN accounts a ON a.id = m.account_id JOIN local_folders lf ON lf.id = ?2 \
             WHERE m.id = ?1",
            params![message_id, folder_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    match row {
        Some((email, mid, folder_sync)) if !folder_sync.is_empty() => {
            Ok(crate::db::normalize_msg_id(&mid)
                .map(|m| make_link_key(&email, &m, &folder_sync)))
        }
        _ => Ok(None),
    }
}

pub(crate) fn record_link_tombstone(
    conn: &Connection,
    message_id: i64,
    folder_id: i64,
    at: i64,
) -> Result<()> {
    if let Some(key) = local_link_key(conn, message_id, folder_id)? {
        record_tombstone(conn, ENTITY_LINK, &key, at)?;
    }
    Ok(())
}

pub(crate) fn clear_link_tombstone(
    conn: &Connection,
    message_id: i64,
    folder_id: i64,
) -> Result<()> {
    if let Some(key) = local_link_key(conn, message_id, folder_id)? {
        clear_tombstone(conn, ENTITY_LINK, &key)?;
    }
    Ok(())
}

/// 邮件刚入库时，把之前从其它电脑同步过来、当时还没收到的 mail 的归类补上
pub(crate) fn apply_pending_links(
    conn: &Connection,
    account_id: &str,
    normalized_mid: &str,
    local_message_id: i64,
) -> Result<()> {
    let rows: Vec<(i64, String, i64)> = {
        let mut stmt = conn.prepare(
            "SELECT folder_id, source, added_at FROM pending_local_links \
             WHERE account_id = ?1 AND message_id = ?2",
        )?;
        let rows = stmt
            .query_map(params![account_id, normalized_mid], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows
    };
    if rows.is_empty() {
        return Ok(());
    }
    for (folder_id, source, added_at) in rows {
        conn.execute(
            "INSERT OR IGNORE INTO message_local_folders(message_id, folder_id, source, added_at) \
             VALUES (?1, ?2, ?3, ?4)",
            params![local_message_id, folder_id, source, added_at],
        )?;
        if source == "manual" {
            conn.execute(
                "UPDATE message_local_folders SET source = 'manual' \
                 WHERE message_id = ?1 AND folder_id = ?2 AND source <> 'manual'",
                params![local_message_id, folder_id],
            )?;
        }
    }
    conn.execute(
        "DELETE FROM pending_local_links WHERE account_id = ?1 AND message_id = ?2",
        params![account_id, normalized_mid],
    )?;
    Ok(())
}

fn would_cycle(conn: &Connection, folder_id: i64, parent_id: i64) -> Result<bool> {
    let mut cursor = Some(parent_id);
    let mut seen = HashSet::new();
    while let Some(id) = cursor {
        if id == folder_id || !seen.insert(id) {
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
    pub fn sync_local_folders(&self) -> Result<Vec<SyncLocalFolder>> {
        let conn = self.lock();
        let rows: Vec<(i64, String, Option<i64>, String, i64, i64)> = {
            let mut stmt = conn.prepare(
                "SELECT id, name, parent_id, sync_id, created_at, updated_at FROM local_folders ORDER BY id",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        };
        let by_id: HashMap<i64, String> = rows.iter().map(|r| (r.0, r.3.clone())).collect();
        Ok(rows
            .into_iter()
            .filter(|r| !r.3.is_empty())
            .map(|(_, name, parent_id, sync_id, created_at, updated_at)| SyncLocalFolder {
                sync_id,
                name,
                parent_id: parent_id.and_then(|p| by_id.get(&p).cloned()),
                created_at,
                updated_at,
            })
            .collect())
    }

    pub fn sync_rules(&self) -> Result<Vec<SyncRule>> {
        let conn = self.lock();
        let folder_sync: HashMap<i64, String> = {
            let mut stmt = conn.prepare("SELECT id, sync_id FROM local_folders")?;
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows.into_iter().collect()
        };
        let mut stmt = conn.prepare(
            "SELECT name, enabled, sort, conditions, folder_ids, active_since, created_at, \
               updated_at, sync_id FROM rules ORDER BY sort, id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)? != 0,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, String>(8)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows
            .into_iter()
            .filter(|r| !r.8.is_empty())
            .map(
                |(name, enabled, sort, conditions, folder_ids, active_since, created_at, updated_at, sync_id)| {
                    let folder_ids: Vec<i64> = serde_json::from_str(&folder_ids).unwrap_or_default();
                    SyncRule {
                        sync_id,
                        name,
                        enabled,
                        sort,
                        conditions: serde_json::from_str(&conditions).unwrap_or_default(),
                        folder_ids: folder_ids
                            .into_iter()
                            .filter_map(|id| folder_sync.get(&id).cloned())
                            .collect(),
                        active_since,
                        created_at,
                        updated_at,
                    }
                },
            )
            .collect())
    }

    pub fn sync_local_links(&self) -> Result<Vec<SyncLocalLink>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT a.email, m.message_id, lf.sync_id, mlf.source, mlf.added_at \
             FROM message_local_folders mlf \
             JOIN messages m ON m.id = mlf.message_id \
             JOIN accounts a ON a.id = m.account_id \
             JOIN local_folders lf ON lf.id = mlf.folder_id \
             WHERE m.message_id IS NOT NULL AND TRIM(m.message_id) <> '' AND lf.sync_id <> ''",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut out = Vec::with_capacity(rows.len());
        for (email, raw_mid, folder_id, source, added_at) in rows {
            let Some(mid) = crate::db::normalize_msg_id(&raw_mid) else {
                continue;
            };
            out.push(SyncLocalLink {
                account_email: email,
                message_id: mid,
                folder_id,
                source,
                added_at,
            });
        }
        Ok(out)
    }

    pub fn sync_tombstones(&self) -> Result<Vec<SyncTombstone>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT entity, sync_id, deleted_at FROM sync_tombstones ORDER BY entity, sync_id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(SyncTombstone {
                    entity: r.get(0)?,
                    sync_id: r.get(1)?,
                    deleted_at: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// 合并文件夹树。新设备按 sync_id + 父子关系完整复原；老设备同 ID 按 updated_at 取新。
    pub fn restore_local_folders_sync(&self, folders: &[SyncLocalFolder]) -> Result<usize> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let local: HashMap<String, (i64, i64)> = {
            let mut stmt = tx.prepare(
                "SELECT id, sync_id, updated_at FROM local_folders WHERE sync_id <> ''",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows.into_iter().map(|(id, sid, updated)| (sid, (id, updated))).collect()
        };
        let mut id_by_sync: HashMap<String, i64> =
            local.iter().map(|(sid, (id, _))| (sid.clone(), *id)).collect();
        let mut accepted: Vec<(String, Option<String>)> = Vec::new();
        let mut inserted = 0usize;
        for f in folders {
            if f.sync_id.trim().is_empty() {
                continue;
            }
            let name = f.name.trim();
            if name.is_empty() {
                continue;
            }
            if let Some(&(id, updated)) = local.get(&f.sync_id) {
                if f.updated_at > updated {
                    tx.execute(
                        "UPDATE local_folders SET name = ?2, updated_at = ?3 WHERE id = ?1",
                        params![id, name, f.updated_at],
                    )?;
                    accepted.push((f.sync_id.clone(), f.parent_id.clone()));
                }
                continue;
            }
            if let Some(at) = tombstone_at(&tx, ENTITY_FOLDER, &f.sync_id)? {
                if at >= f.updated_at {
                    continue;
                }
                clear_tombstone(&tx, ENTITY_FOLDER, &f.sync_id)?;
            }
            tx.execute(
                "INSERT INTO local_folders(name, parent_id, created_at, sync_id, updated_at) \
                 VALUES (?1, NULL, ?2, ?3, ?4)",
                params![name, f.created_at, f.sync_id, f.updated_at],
            )?;
            let id = tx.last_insert_rowid();
            id_by_sync.insert(f.sync_id.clone(), id);
            accepted.push((f.sync_id.clone(), f.parent_id.clone()));
            inserted += 1;
        }
        for (sync_id, parent_sync) in accepted {
            let Some(id) = id_by_sync.get(&sync_id).copied() else {
                continue;
            };
            let target = parent_sync
                .as_deref()
                .and_then(|p| {
                    if p == sync_id {
                        None
                    } else {
                        id_by_sync.get(p).copied()
                    }
                })
                .filter(|pid| !would_cycle(&tx, id, *pid).unwrap_or(true));
            let current: Option<i64> = tx.query_row(
                "SELECT parent_id FROM local_folders WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )?;
            if current != target {
                tx.execute(
                    "UPDATE local_folders SET parent_id = ?2 WHERE id = ?1",
                    params![id, target],
                )?;
            }
        }
        tx.commit()?;
        Ok(inserted)
    }

    pub fn restore_rules_sync(&self, rules: &[SyncRule]) -> Result<usize> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let folder_by_sync: HashMap<String, i64> = {
            let mut stmt = tx.prepare("SELECT sync_id, id FROM local_folders WHERE sync_id <> ''")?;
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows.into_iter().collect()
        };
        let local: HashMap<String, (i64, i64)> = {
            let mut stmt = tx.prepare("SELECT id, sync_id, updated_at FROM rules WHERE sync_id <> ''")?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows.into_iter().map(|(id, sid, updated)| (sid, (id, updated))).collect()
        };
        let mut inserted = 0usize;
        for r in rules {
            if r.sync_id.trim().is_empty() || r.name.trim().is_empty() {
                continue;
            }
            let folder_ids: Vec<i64> = r
                .folder_ids
                .iter()
                .filter_map(|sid| folder_by_sync.get(sid).copied())
                .collect();
            let conditions = serde_json::to_string(&r.conditions)?;
            let folder_json = serde_json::to_string(&folder_ids)?;
            if let Some(&(id, updated)) = local.get(&r.sync_id) {
                if r.updated_at > updated {
                    tx.execute(
                        "UPDATE rules SET name = ?2, enabled = ?3, sort = ?4, conditions = ?5, \
                           folder_ids = ?6, active_since = ?7, updated_at = ?8 WHERE id = ?1",
                        params![
                            id,
                            r.name.trim(),
                            r.enabled as i32,
                            r.sort,
                            conditions,
                            folder_json,
                            r.active_since,
                            r.updated_at
                        ],
                    )?;
                }
                continue;
            }
            if let Some(at) = tombstone_at(&tx, ENTITY_RULE, &r.sync_id)? {
                if at >= r.updated_at {
                    continue;
                }
                clear_tombstone(&tx, ENTITY_RULE, &r.sync_id)?;
            }
            tx.execute(
                "INSERT INTO rules(name, enabled, sort, conditions, folder_ids, active_since, \
                   created_at, updated_at, sync_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    r.name.trim(),
                    r.enabled as i32,
                    r.sort,
                    conditions,
                    folder_json,
                    r.active_since,
                    r.created_at,
                    r.updated_at,
                    r.sync_id
                ],
            )?;
            inserted += 1;
        }
        tx.commit()?;
        Ok(inserted)
    }

    /// 恢复邮件与本地文件夹的归类关系。邮件还没同步到的先记成待归类，邮件一到就补上。
    pub fn restore_links_sync(&self, links: &[SyncLocalLink]) -> Result<usize> {
        if links.is_empty() {
            return Ok(0);
        }
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let folders: HashMap<String, i64> = {
            let mut stmt = tx.prepare("SELECT sync_id, id FROM local_folders WHERE sync_id <> ''")?;
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows.into_iter().collect()
        };
        let accounts: HashMap<String, String> = {
            let mut stmt = tx.prepare("SELECT email, id FROM accounts")?;
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows.into_iter()
                .map(|(email, id)| (email.trim().to_lowercase(), id))
                .collect()
        };
        let mut messages: HashMap<(String, String), i64> = HashMap::new();
        {
            let mut stmt = tx.prepare(
                "SELECT id, account_id, message_id FROM messages \
                 WHERE message_id IS NOT NULL AND TRIM(message_id) <> ''",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            for (id, account_id, raw_mid) in rows {
                if let Some(mid) = crate::db::normalize_msg_id(&raw_mid) {
                    messages.insert((account_id, mid), id);
                }
            }
        }
        let mut applied = 0usize;
        for l in links {
            let Some(mid) = crate::db::normalize_msg_id(&l.message_id) else {
                continue;
            };
            let account_key = l.account_email.trim().to_lowercase();
            if account_key.is_empty() || l.folder_id.is_empty() {
                continue;
            }
            let key = make_link_key(&l.account_email, &mid, &l.folder_id);
            if let Some(at) = tombstone_at(&tx, ENTITY_LINK, &key)? {
                if at >= l.added_at {
                    continue;
                }
                clear_tombstone(&tx, ENTITY_LINK, &key)?;
            }
            let Some(account_id) = accounts.get(&account_key).cloned() else {
                continue;
            };
            let Some(&folder_id) = folders.get(&l.folder_id) else {
                continue;
            };
            let source = if l.source == "rule" { "rule" } else { "manual" };
            if let Some(&msg_id) = messages.get(&(account_id.clone(), mid.clone())) {
                let n = tx.execute(
                    "INSERT OR IGNORE INTO message_local_folders(message_id, folder_id, source, added_at) \
                     VALUES (?1, ?2, ?3, ?4)",
                    params![msg_id, folder_id, source, l.added_at],
                )?;
                if n > 0 {
                    applied += 1;
                }
                if source == "manual" {
                    tx.execute(
                        "UPDATE message_local_folders SET source = 'manual' \
                         WHERE message_id = ?1 AND folder_id = ?2 AND source <> 'manual'",
                        params![msg_id, folder_id],
                    )?;
                }
            } else {
                tx.execute(
                    "INSERT INTO pending_local_links(account_id, message_id, folder_id, source, added_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5) \
                     ON CONFLICT(account_id, message_id, folder_id) DO UPDATE SET \
                       source = CASE WHEN excluded.source = 'manual' THEN 'manual' ELSE source END, \
                       added_at = MAX(added_at, excluded.added_at)",
                    params![account_id, mid, folder_id, source, l.added_at],
                )?;
                applied += 1;
            }
        }
        tx.commit()?;
        Ok(applied)
    }

    /// 先把远端墓碑合进来：只删比它旧的数据；本地已经更新过的对象保留并忽略旧墓碑。
    pub fn apply_sync_tombstones(&self, tombstones: &[SyncTombstone]) -> Result<()> {
        if tombstones.is_empty() {
            return Ok(());
        }
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        for t in tombstones {
            match t.entity.as_str() {
                ENTITY_FOLDER => {
                    let local: Option<(i64, i64)> = tx
                        .query_row(
                            "SELECT id, updated_at FROM local_folders WHERE sync_id = ?1",
                            params![t.sync_id],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    match local {
                        Some((_, updated)) if updated > t.deleted_at => continue,
                        Some((id, _)) => {
                            let removed: Vec<i64> = {
                                let mut stmt = tx.prepare(
                                    "WITH RECURSIVE subtree(id) AS ( \
                                       SELECT ?1 \
                                       UNION ALL \
                                       SELECT lf.id FROM local_folders lf \
                                       JOIN subtree s ON lf.parent_id = s.id \
                                     ) SELECT id FROM subtree",
                                )?;
                                let rows = stmt
                                    .query_map(params![id], |r| r.get(0))?
                                    .collect::<rusqlite::Result<Vec<_>>>()?;
                                rows
                            };
                            tx.execute("DELETE FROM local_folders WHERE id = ?1", params![id])?;
                            // 规则里的 folder_ids 是 JSON，外键管不到，顺手清掉被删文件夹的本地 id
                            let rules: Vec<(i64, String)> = {
                                let mut stmt = tx.prepare("SELECT id, folder_ids FROM rules")?;
                                let rows = stmt
                                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                                    .collect::<rusqlite::Result<Vec<_>>>()?;
                                rows
                            };
                            for (rule_id, raw) in rules {
                                let mut ids: Vec<i64> =
                                    serde_json::from_str(&raw).unwrap_or_default();
                                let before = ids.len();
                                ids.retain(|fid| !removed.contains(fid));
                                if ids.len() != before {
                                    tx.execute(
                                        "UPDATE rules SET folder_ids = ?2 WHERE id = ?1",
                                        params![rule_id, serde_json::to_string(&ids)?],
                                    )?;
                                }
                            }
                        }
                        None => {}
                    }
                    record_tombstone(&tx, ENTITY_FOLDER, &t.sync_id, t.deleted_at)?;
                }
                ENTITY_RULE => {
                    let local: Option<(i64, i64)> = tx
                        .query_row(
                            "SELECT id, updated_at FROM rules WHERE sync_id = ?1",
                            params![t.sync_id],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    match local {
                        Some((_, updated)) if updated > t.deleted_at => continue,
                        Some((id, _)) => {
                            tx.execute("DELETE FROM rules WHERE id = ?1", params![id])?;
                        }
                        None => {}
                    }
                    record_tombstone(&tx, ENTITY_RULE, &t.sync_id, t.deleted_at)?;
                }
                ENTITY_CONTACT => {
                    let local: Option<(i64, i64)> = tx
                        .query_row(
                            "SELECT id, updated_at FROM contacts WHERE email = ?1 COLLATE NOCASE",
                            params![t.sync_id],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    match local {
                        Some((_, updated)) if updated > t.deleted_at => continue,
                        Some((id, _)) => {
                            tx.execute("DELETE FROM contacts WHERE id = ?1", params![id])?;
                        }
                        None => {}
                    }
                    record_tombstone(&tx, ENTITY_CONTACT, &t.sync_id.to_lowercase(), t.deleted_at)?;
                }
                ENTITY_GROUP => {
                    let local: Option<(String, i64)> = tx
                        .query_row(
                            "SELECT id, updated_at FROM mail_groups WHERE id = ?1",
                            params![t.sync_id],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    match local {
                        Some((_, updated)) if updated > t.deleted_at => continue,
                        Some((id, _)) => {
                            tx.execute("DELETE FROM mail_groups WHERE id = ?1", params![id])?;
                        }
                        None => {}
                    }
                    record_tombstone(&tx, ENTITY_GROUP, &t.sync_id, t.deleted_at)?;
                }
                ENTITY_LINK => {
                    let parts: Vec<&str> = t.sync_id.splitn(3, '|').collect();
                    if parts.len() == 3 {
                        let email = parts[0];
                        let mid = parts[1];
                        let folder_sync = parts[2];
                        let account_id: Option<String> = tx
                            .query_row(
                                "SELECT id FROM accounts WHERE email = ?1 COLLATE NOCASE",
                                params![email],
                                |r| r.get(0),
                            )
                            .optional()?;
                        let folder_id: Option<i64> = tx
                            .query_row(
                                "SELECT id FROM local_folders WHERE sync_id = ?1",
                                params![folder_sync],
                                |r| r.get(0),
                            )
                            .optional()?;
                        if let (Some(account_id), Some(folder_id)) = (&account_id, folder_id) {
                            let msg_id: Option<i64> = {
                                let mut stmt = tx.prepare(
                                    "SELECT id, message_id FROM messages WHERE account_id = ?1 \
                                     AND message_id IS NOT NULL AND TRIM(message_id) <> ''",
                                )?;
                                let rows = stmt
                                    .query_map(params![account_id], |r| {
                                        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                                    })?
                                    .collect::<rusqlite::Result<Vec<_>>>()?;
                                rows.into_iter().find_map(|(id, raw)| {
                                    (crate::db::normalize_msg_id(&raw).as_deref() == Some(mid))
                                        .then_some(id)
                                })
                            };
                            if let Some(msg_id) = msg_id {
                                let added_at: Option<i64> = tx
                                    .query_row(
                                        "SELECT added_at FROM message_local_folders \
                                         WHERE message_id = ?1 AND folder_id = ?2",
                                        params![msg_id, folder_id],
                                        |r| r.get(0),
                                    )
                                    .optional()?;
                                if let Some(added_at) = added_at {
                                    if added_at > t.deleted_at {
                                        continue;
                                    }
                                }
                                tx.execute(
                                    "DELETE FROM message_local_folders \
                                     WHERE message_id = ?1 AND folder_id = ?2",
                                    params![msg_id, folder_id],
                                )?;
                            }
                            tx.execute(
                                "DELETE FROM pending_local_links \
                                 WHERE account_id = ?1 AND message_id = ?2 AND folder_id = ?3",
                                params![account_id, mid, folder_id],
                            )?;
                        }
                    }
                    record_tombstone(&tx, ENTITY_LINK, &t.sync_id, t.deleted_at)?;
                }
                _ => {}
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn clear_all_sync_tombstones(&self) -> Result<()> {
        self.lock().execute("DELETE FROM sync_tombstones", [])?;
        Ok(())
    }
}
