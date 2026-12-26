use rusqlite::{params, OptionalExtension, Row};

use crate::db::Store;
use crate::error::*;
use crate::model::*;

const COLS: &str = "id, email, display_name, label, provider, imap_host, imap_port, imap_security, \
                    imap_user, smtp_host, smtp_port, smtp_security, smtp_user, tls_mode, is_default, \
                    enabled, poll_interval, idle_enabled, initial_sync_days, sort, created_at";

fn from_row(r: &Row) -> rusqlite::Result<Account> {
    Ok(Account {
        id: r.get(0)?,
        email: r.get(1)?,
        display_name: r.get(2)?,
        label: r.get(3)?,
        provider: r.get(4)?,
        imap: ServerConf {
            host: r.get(5)?,
            port: r.get(6)?,
            security: Security::parse(&r.get::<_, String>(7)?),
            username: r.get(8)?,
        },
        smtp: ServerConf {
            host: r.get(9)?,
            port: r.get(10)?,
            security: Security::parse(&r.get::<_, String>(11)?),
            username: r.get(12)?,
        },
        tls_mode: tls_mode_from_str(&r.get::<_, String>(13)?),
        is_default: r.get(14)?,
        enabled: r.get(15)?,
        poll_interval_secs: r.get(16)?,
        idle_enabled: r.get(17)?,
        initial_sync_days: r.get(18)?,
        sort: r.get(19)?,
        created_at: r.get(20)?,
    })
}

pub fn tls_mode_from_str(s: &str) -> TlsMode {
    match s {
        "compat" => TlsMode::Compat,
        "insecure" => TlsMode::Insecure,
        _ => TlsMode::Strict,
    }
}

pub fn tls_mode_str(m: TlsMode) -> &'static str {
    match m {
        TlsMode::Strict => "strict",
        TlsMode::Compat => "compat",
        TlsMode::Insecure => "insecure",
    }
}

impl Store {
    pub fn list_accounts(&self) -> Result<Vec<Account>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {COLS} FROM accounts ORDER BY sort, created_at"
        ))?;
        let rows = stmt
            .query_map([], from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn get_account(&self, id: &str) -> Result<Account> {
        let conn = self.lock();
        conn.query_row(
            &format!("SELECT {COLS} FROM accounts WHERE id = ?1"),
            params![id],
            from_row,
        )
        .optional()?
        .ok_or_else(|| Error::AccountNotFound(id.to_string()))
    }

    pub fn account_by_email(&self, email: &str) -> Result<Option<Account>> {
        let conn = self.lock();
        Ok(conn
            .query_row(
                &format!("SELECT {COLS} FROM accounts WHERE email = ?1"),
                params![email],
                from_row,
            )
            .optional()?)
    }

    pub fn default_account(&self) -> Result<Option<Account>> {
        let conn = self.lock();
        Ok(conn
            .query_row(
                &format!(
                    "SELECT {COLS} FROM accounts WHERE enabled = 1 \
                     ORDER BY is_default DESC, sort, created_at LIMIT 1"
                ),
                [],
                from_row,
            )
            .optional()?)
    }

    pub fn insert_account(&self, a: &Account) -> Result<()> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO accounts(id, email, display_name, label, provider, imap_host, imap_port, \
               imap_security, imap_user, smtp_host, smtp_port, smtp_security, smtp_user, tls_mode, \
               is_default, enabled, poll_interval, idle_enabled, initial_sync_days, sort, \
               created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, \
               ?18, ?19, ?20, ?21, ?21)",
            params![
                a.id,
                a.email,
                a.display_name,
                a.label,
                a.provider,
                a.imap.host,
                a.imap.port,
                a.imap.security.as_str(),
                a.imap.username,
                a.smtp.host,
                a.smtp.port,
                a.smtp.security.as_str(),
                a.smtp.username,
                tls_mode_str(a.tls_mode),
                a.is_default,
                a.enabled,
                a.poll_interval_secs,
                a.idle_enabled,
                a.initial_sync_days,
                a.sort,
                a.created_at,
            ],
        )?;
        Ok(())
    }

    pub fn update_account(&self, a: &Account) -> Result<()> {
        let conn = self.lock();
        conn.execute(
            "UPDATE accounts SET email = ?2, display_name = ?3, label = ?4, provider = ?5, \
               imap_host = ?6, imap_port = ?7, imap_security = ?8, imap_user = ?9, \
               smtp_host = ?10, smtp_port = ?11, smtp_security = ?12, smtp_user = ?13, \
               tls_mode = ?14, is_default = ?15, enabled = ?16, poll_interval = ?17, \
               idle_enabled = ?18, initial_sync_days = ?19, sort = ?20, updated_at = ?21 \
             WHERE id = ?1",
            params![
                a.id,
                a.email,
                a.display_name,
                a.label,
                a.provider,
                a.imap.host,
                a.imap.port,
                a.imap.security.as_str(),
                a.imap.username,
                a.smtp.host,
                a.smtp.port,
                a.smtp.security.as_str(),
                a.smtp.username,
                tls_mode_str(a.tls_mode),
                a.is_default,
                a.enabled,
                a.poll_interval_secs,
                a.idle_enabled,
                a.initial_sync_days,
                a.sort,
                super::now(),
            ],
        )?;
        Ok(())
    }

    pub fn delete_account(&self, id: &str) -> Result<()> {
        self.lock().execute("DELETE FROM accounts WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// 设为默认发件账号（同时取消其它账号的默认标记）
    pub fn set_default_account(&self, id: &str) -> Result<()> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        tx.execute("UPDATE accounts SET is_default = 0", [])?;
        tx.execute(
            "UPDATE accounts SET is_default = 1 WHERE id = ?1",
            params![id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// 每个账号的未读数。只数收件箱，和「全部收件箱」视图及其「未读」筛选
    /// 同一口径——徽标要是把病毒文件夹之类的未读也算进来，切到未读却看不到，
    /// 看起来就像徽标在骗人。
    pub fn unread_by_account(&self) -> Result<Vec<(String, i64)>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT m.account_id, COUNT(*) FROM messages m \
             JOIN folders f ON f.id = m.folder_id \
             WHERE m.unread = 1 AND f.role = 'inbox' \
             GROUP BY m.account_id",
        )?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
}
