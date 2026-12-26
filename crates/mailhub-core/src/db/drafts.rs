use rusqlite::{params, OptionalExtension, Row};

use crate::address;
use crate::error::*;
use crate::model::Draft;
use crate::db::Store;

const COLS: &str = "id, account_id, to_addrs, cc_addrs, bcc_addrs, subject, body_html, body_text, \
                    attachments, in_reply_to, refs, updated_at";

fn row(r: &Row) -> rusqlite::Result<Draft> {
    let to: String = r.get(2)?;
    let cc: String = r.get(3)?;
    let bcc: String = r.get(4)?;
    let atts: String = r.get(8)?;
    let refs: String = r.get(10)?;
    Ok(Draft {
        id: Some(r.get(0)?),
        account_id: r.get(1)?,
        to: address::from_json(&to),
        cc: address::from_json(&cc),
        bcc: address::from_json(&bcc),
        subject: r.get(5)?,
        body_html: r.get(6)?,
        body_text: r.get(7)?,
        attachments: serde_json::from_str(&atts).unwrap_or_default(),
        in_reply_to: r.get(9)?,
        references: refs.split_whitespace().map(String::from).collect(),
        updated_at: r.get(11)?,
    })
}

impl Store {
    pub fn list_drafts(&self, account_id: Option<&str>) -> Result<Vec<Draft>> {
        let conn = self.lock();
        let acc = account_id.filter(|a| !a.is_empty() && *a != "all");
        let mut stmt = conn.prepare(&format!(
            "SELECT {COLS} FROM drafts WHERE (?1 IS NULL OR account_id = ?1) \
             ORDER BY updated_at DESC"
        ))?;
        let rows = stmt
            .query_map(params![acc], row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn get_draft(&self, id: i64) -> Result<Draft> {
        self.lock()
            .query_row(
                &format!("SELECT {COLS} FROM drafts WHERE id = ?1"),
                params![id],
                row,
            )
            .optional()?
            .ok_or_else(|| Error::general(format!("草稿不存在: {id}")))
    }

    /// 新建或覆盖保存，返回草稿 id。
    pub fn upsert_draft(&self, d: &Draft) -> Result<i64> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let atts = serde_json::to_string(&d.attachments)?;
        let refs = d.references.join(" ");
        let updated = super::now();
        match d.id {
            Some(id) => {
                let exists: Option<i64> = tx
                    .query_row("SELECT id FROM drafts WHERE id = ?1", params![id], |r| r.get(0))
                    .optional()?;
                if exists.is_some() {
                    tx.execute(
                        "UPDATE drafts SET account_id = ?2, to_addrs = ?3, cc_addrs = ?4, \
                           bcc_addrs = ?5, subject = ?6, body_html = ?7, body_text = ?8, \
                           attachments = ?9, in_reply_to = ?10, refs = ?11, updated_at = ?12 \
                         WHERE id = ?1",
                        params![
                            id,
                            d.account_id,
                            address::to_json(&d.to),
                            address::to_json(&d.cc),
                            address::to_json(&d.bcc),
                            d.subject,
                            d.body_html,
                            d.body_text,
                            atts,
                            d.in_reply_to,
                            refs,
                            updated
                        ],
                    )?;
                    tx.commit()?;
                    Ok(id)
                } else {
                    drop(tx);
                    self.upsert_draft(&Draft { id: None, ..d.clone() })
                }
            }
            None => {
                tx.execute(
                    "INSERT INTO drafts(account_id, to_addrs, cc_addrs, bcc_addrs, subject, \
                       body_html, body_text, attachments, in_reply_to, refs, updated_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                    params![
                        d.account_id,
                        address::to_json(&d.to),
                        address::to_json(&d.cc),
                        address::to_json(&d.bcc),
                        d.subject,
                        d.body_html,
                        d.body_text,
                        atts,
                        d.in_reply_to,
                        refs,
                        updated
                    ],
                )?;
                let id = tx.last_insert_rowid();
                tx.commit()?;
                Ok(id)
            }
        }
    }

    pub fn delete_draft(&self, id: i64) -> Result<()> {
        self.lock()
            .execute("DELETE FROM drafts WHERE id = ?1", params![id])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::address::Addr;
    use crate::model::DraftAttachment;
    use crate::db::testutil;

    #[test]
    fn draft_roundtrip() {
        let store = Store::open_memory().unwrap();
        store.insert_account(&testutil::account()).unwrap();
        let d = Draft {
            id: None,
            account_id: "a1".into(),
            to: vec![Addr::new("张三", "z@x.com")],
            subject: "主题".into(),
            body_html: "<p>hi</p>".into(),
            attachments: vec![DraftAttachment {
                path: "C:/tmp/a.pdf".into(),
                name: "a.pdf".into(),
                size: 12,
            }],
            ..Default::default()
        };
        let id = store.upsert_draft(&d).unwrap();
        let got = store.get_draft(id).unwrap();
        assert_eq!(got.to[0].email, "z@x.com");
        assert_eq!(got.attachments.len(), 1);
        assert_eq!(store.list_drafts(None).unwrap().len(), 1);
        let d2 = Draft {
            id: Some(id),
            subject: "改了".into(),
            ..d.clone()
        };
        assert_eq!(store.upsert_draft(&d2).unwrap(), id);
        assert_eq!(store.list_drafts(None).unwrap().len(), 1);
        assert_eq!(store.get_draft(id).unwrap().subject, "改了");
        store.delete_draft(id).unwrap();
        assert!(store.list_drafts(None).unwrap().is_empty());
    }
}
