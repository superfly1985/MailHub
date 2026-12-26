use rusqlite::{params, Row};

use crate::db::Store;
use crate::error::Result;

#[derive(Debug, Clone)]
pub struct PendingOp {
    pub id: i64,
    pub folder_id: i64,
    pub uid: u32,
    /// JSON：{"type":"flags","query":"+FLAGS (\\Seen)"} / {"type":"move","to":"文件夹"} / {"type":"delete"}
    pub op: serde_json::Value,
}

impl Store {
    /// 记一条待回放的操作，返回这条记录的 id（服务器做完后用它销账）。
    pub fn enqueue_op(&self, account_id: &str, folder_id: i64, uid: u32, op: serde_json::Value) -> Result<i64> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO pending_ops(account_id, folder_id, uid, op, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![account_id, folder_id, uid, op.to_string(), super::now()],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn list_pending(&self, account_id: &str) -> Result<Vec<PendingOp>> {
        let conn = self.lock();
        let mut stmt =
            conn.prepare("SELECT id, folder_id, uid, op FROM pending_ops WHERE account_id = ?1 ORDER BY id")?;
        let rows = stmt
            .query_map(params![account_id], |r: &Row| -> rusqlite::Result<PendingOp> {
                let op: String = r.get(3)?;
                Ok(PendingOp {
                    id: r.get(0)?,
                    folder_id: r.get(1)?,
                    uid: r.get::<_, i64>(2)? as u32,
                    op: serde_json::from_str(&op).unwrap_or(serde_json::Value::Null),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn delete_pending(&self, id: i64) -> Result<()> {
        self.lock()
            .execute("DELETE FROM pending_ops WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn clear_pending(&self, account_id: &str) -> Result<()> {
        self.lock()
            .execute("DELETE FROM pending_ops WHERE account_id = ?1", params![account_id])?;
        Ok(())
    }
}
