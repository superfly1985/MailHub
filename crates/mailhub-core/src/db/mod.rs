//! 本地存储：SQLite + FTS5 全文索引。所有数据都在本机，不上传任何地方。

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use rusqlite::types::ValueRef;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

mod accounts;
mod contacts;
mod drafts;
mod folders;
mod groups;
mod local_folders;
mod messages;
mod pending;
mod rules;
mod stats;

pub use folders::{infer_role, FolderSyncState};
pub use messages::{make_snippet, normalize_msg_id, NewAttachment, NewMessage};
pub use pending::PendingOp;

pub struct Store {
    conn: Mutex<Connection>,
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS settings(
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS accounts(
  id                 TEXT PRIMARY KEY,
  email              TEXT NOT NULL UNIQUE COLLATE NOCASE,
  display_name       TEXT NOT NULL DEFAULT '',
  label              TEXT NOT NULL DEFAULT '',
  provider           TEXT NOT NULL DEFAULT 'custom',
  imap_host          TEXT NOT NULL,
  imap_port          INTEGER NOT NULL,
  imap_security      TEXT NOT NULL DEFAULT 'ssl',
  imap_user          TEXT NOT NULL DEFAULT '',
  smtp_host          TEXT NOT NULL,
  smtp_port          INTEGER NOT NULL,
  smtp_security      TEXT NOT NULL DEFAULT 'ssl',
  smtp_user          TEXT NOT NULL DEFAULT '',
  tls_mode           TEXT NOT NULL DEFAULT 'strict',
  is_default         INTEGER NOT NULL DEFAULT 0,
  enabled            INTEGER NOT NULL DEFAULT 1,
  poll_interval      INTEGER NOT NULL DEFAULT 60,
  idle_enabled       INTEGER NOT NULL DEFAULT 1,
  initial_sync_days  INTEGER NOT NULL DEFAULT 90,
  sort               INTEGER NOT NULL DEFAULT 0,
  created_at         INTEGER NOT NULL,
  updated_at         INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS folders(
  id            INTEGER PRIMARY KEY AUTOINCREMENT,
  account_id    TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  name          TEXT NOT NULL,
  display_name  TEXT NOT NULL,
  role          TEXT NOT NULL DEFAULT 'other',
  delimiter     TEXT NOT NULL DEFAULT '/',
  uid_validity  INTEGER,
  uid_next      INTEGER,
  last_uid      INTEGER NOT NULL DEFAULT 0,
  synced        INTEGER NOT NULL DEFAULT 0,
  last_synced   INTEGER,
  sort          INTEGER NOT NULL DEFAULT 0,
  UNIQUE(account_id, name)
);
CREATE INDEX IF NOT EXISTS folders_role ON folders(role);

-- uid 为 NULL 表示只存在于本地（例如已发送但还没同步到服务器的那份副本）
CREATE TABLE IF NOT EXISTS messages(
  id                INTEGER PRIMARY KEY AUTOINCREMENT,
  account_id        TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  folder_id         INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
  uid               INTEGER,
  message_id        TEXT,
  in_reply_to       TEXT,
  refs              TEXT NOT NULL DEFAULT '',
  subject           TEXT NOT NULL DEFAULT '',
  from_name         TEXT NOT NULL DEFAULT '',
  from_email        TEXT NOT NULL DEFAULT '',
  to_addrs          TEXT NOT NULL DEFAULT '[]',
  cc_addrs          TEXT NOT NULL DEFAULT '[]',
  bcc_addrs         TEXT NOT NULL DEFAULT '[]',
  reply_to_addrs    TEXT NOT NULL DEFAULT '[]',
  recipients        TEXT NOT NULL DEFAULT '',
  date              INTEGER NOT NULL,
  internal_date     INTEGER NOT NULL DEFAULT 0,
  size              INTEGER NOT NULL DEFAULT 0,
  unread            INTEGER NOT NULL DEFAULT 0,
  starred           INTEGER NOT NULL DEFAULT 0,
  draft             INTEGER NOT NULL DEFAULT 0,
  answered          INTEGER NOT NULL DEFAULT 0,
  forwarded         INTEGER NOT NULL DEFAULT 0,
  has_attachments   INTEGER NOT NULL DEFAULT 0,
  attachment_count  INTEGER NOT NULL DEFAULT 0,
  snippet           TEXT NOT NULL DEFAULT '',
  body_text         TEXT NOT NULL DEFAULT '',
  body_html         TEXT NOT NULL DEFAULT '',
  eml_path          TEXT,
  downloaded        INTEGER NOT NULL DEFAULT 0,
  headers           TEXT,
  added_at          INTEGER NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS messages_folder_uid
  ON messages(folder_id, uid) WHERE uid IS NOT NULL;
CREATE INDEX IF NOT EXISTS messages_folder_date ON messages(folder_id, date DESC);
CREATE INDEX IF NOT EXISTS messages_account_date ON messages(account_id, date DESC);
CREATE INDEX IF NOT EXISTS messages_msgid ON messages(message_id);
CREATE INDEX IF NOT EXISTS messages_from ON messages(from_email);

CREATE TABLE IF NOT EXISTS attachments(
  id           INTEGER PRIMARY KEY AUTOINCREMENT,
  message_id   INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
  idx          INTEGER NOT NULL DEFAULT 0,
  filename     TEXT NOT NULL DEFAULT '',
  content_type TEXT NOT NULL DEFAULT 'application/octet-stream',
  size         INTEGER NOT NULL DEFAULT 0,
  content_id   TEXT,
  inline       INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS attachments_message ON attachments(message_id);

CREATE TABLE IF NOT EXISTS contacts(
  id         INTEGER PRIMARY KEY AUTOINCREMENT,
  name       TEXT NOT NULL DEFAULT '',
  email      TEXT NOT NULL UNIQUE COLLATE NOCASE,
  note       TEXT NOT NULL DEFAULT '',
  grp        TEXT NOT NULL DEFAULT '',
  source     TEXT NOT NULL DEFAULT 'manual',
  hit_count  INTEGER NOT NULL DEFAULT 0,
  first_seen INTEGER NOT NULL,
  last_seen  INTEGER NOT NULL,
  enabled    INTEGER NOT NULL DEFAULT 1
);

-- 邮件组（群发用的收件人集合）。名字唯一：跨设备合并按名字对上
CREATE TABLE IF NOT EXISTS mail_groups(
  id         TEXT PRIMARY KEY,
  name       TEXT NOT NULL UNIQUE,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS mail_group_members(
  group_id TEXT NOT NULL REFERENCES mail_groups(id) ON DELETE CASCADE,
  email    TEXT NOT NULL,
  name     TEXT NOT NULL DEFAULT '',
  PRIMARY KEY(group_id, email)
);

CREATE TABLE IF NOT EXISTS drafts(
  id         INTEGER PRIMARY KEY AUTOINCREMENT,
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  to_addrs   TEXT NOT NULL DEFAULT '[]',
  cc_addrs   TEXT NOT NULL DEFAULT '[]',
  bcc_addrs  TEXT NOT NULL DEFAULT '[]',
  subject    TEXT NOT NULL DEFAULT '',
  body_html  TEXT NOT NULL DEFAULT '',
  body_text  TEXT NOT NULL DEFAULT '',
  attachments TEXT NOT NULL DEFAULT '[]',
  in_reply_to TEXT,
  refs TEXT NOT NULL DEFAULT '',
  updated_at INTEGER NOT NULL
);

-- 断网时做的标记/移动/删除，重连后按顺序回放
CREATE TABLE IF NOT EXISTS pending_ops(
  id         INTEGER PRIMARY KEY AUTOINCREMENT,
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  folder_id  INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
  uid        INTEGER NOT NULL,
  op         TEXT NOT NULL,
  created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS pending_account ON pending_ops(account_id);

-- 本地虚拟文件夹：树形结构，只在本地归类邮件，不映射到服务器
CREATE TABLE IF NOT EXISTS local_folders(
  id         INTEGER PRIMARY KEY AUTOINCREMENT,
  name       TEXT NOT NULL,
  parent_id  INTEGER REFERENCES local_folders(id) ON DELETE CASCADE,
  created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS local_folders_parent ON local_folders(parent_id);

-- 邮件与本地文件夹的多对多关系。删文件夹只删归类关系，绝不删邮件
CREATE TABLE IF NOT EXISTS message_local_folders(
  message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
  folder_id  INTEGER NOT NULL REFERENCES local_folders(id) ON DELETE CASCADE,
  source     TEXT NOT NULL DEFAULT 'manual',
  added_at   INTEGER NOT NULL,
  PRIMARY KEY(message_id, folder_id)
);
CREATE INDEX IF NOT EXISTS message_local_folders_folder ON message_local_folders(folder_id);

-- 本地收信规则；conditions/folder_ids 存 JSON
CREATE TABLE IF NOT EXISTS rules(
  id           INTEGER PRIMARY KEY AUTOINCREMENT,
  name         TEXT NOT NULL,
  enabled      INTEGER NOT NULL DEFAULT 1,
  sort         INTEGER NOT NULL DEFAULT 0,
  conditions   TEXT NOT NULL DEFAULT '{}',
  folder_ids   TEXT NOT NULL DEFAULT '[]',
  active_since INTEGER NOT NULL DEFAULT 0,
  created_at   INTEGER NOT NULL,
  updated_at   INTEGER NOT NULL
);

-- 全文索引（无内容表，正文由触发器和代码维护；contentless_delete 允许按 rowid 删除）。
CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
  subject, from_name, from_email, recipients, body_text, snippet,
  content='', contentless_delete=1, tokenize='unicode61'
);

-- fts_text() 是注册进 SQLite 的标量函数：给汉字补空格，见 search::fts_text
CREATE TRIGGER IF NOT EXISTS messages_fts_ins AFTER INSERT ON messages BEGIN
  INSERT INTO messages_fts(rowid, subject, from_name, from_email, recipients, body_text, snippet)
  VALUES (new.id, fts_text(new.subject), fts_text(new.from_name), fts_text(new.from_email),
          fts_text(new.recipients), fts_text(new.body_text), fts_text(new.snippet));
END;
CREATE TRIGGER IF NOT EXISTS messages_fts_del AFTER DELETE ON messages BEGIN
  DELETE FROM messages_fts WHERE rowid = old.id;
END;
"#;

pub fn now() -> i64 {
    chrono::Local::now().timestamp()
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)
            .map_err(|e| Error::general(format!("打开数据库失败 {}: {e}", path.display())))?;
        Self::init(conn)
    }

    pub fn open_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init(conn)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON; \
             PRAGMA busy_timeout=5000; PRAGMA temp_store=MEMORY;",
        )?;
        conn.create_scalar_function(
            "fts_text",
            1,
            rusqlite::functions::FunctionFlags::SQLITE_UTF8
                | rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC,
            |ctx| -> rusqlite::Result<String> {
                Ok(match ctx.get_raw(0) {
                    ValueRef::Null => String::new(),
                    v => crate::search::fts_text(v.as_str()?),
                })
            },
        )?;
        conn.execute_batch(SCHEMA)?;
        // 老库补列：表已存在时 CREATE TABLE 不生效，这里轻量迁移，失败（已有该列）忽略
        let _ = conn.execute("ALTER TABLE contacts ADD COLUMN enabled INTEGER NOT NULL DEFAULT 1", []);
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// 拿到连接锁。某线程 panic 时锁会中毒，这里直接接管，不要让整个程序跟着挂掉。
    pub fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn vacuum(&self) -> Result<()> {
        self.lock().execute_batch("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA optimize;")?;
        Ok(())
    }
}

// ---------- 设置 ----------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    /// 关闭窗口时最小化到托盘而不是退出
    #[serde(default = "default_true")]
    pub minimize_to_tray: bool,
    /// 开机自启
    #[serde(default)]
    pub autostart: bool,
    /// 阅读窗格：right / bottom / off
    #[serde(default = "default_reading_pane")]
    pub reading_pane: String,
    /// 打开邮件后自动标为已读
    #[serde(default = "default_true")]
    pub mark_read_on_open: bool,
    /// 打开邮件后延迟多少毫秒标已读
    #[serde(default = "default_mark_read_delay_ms")]
    pub mark_read_delay_ms: u64,
    /// 列表字号：small / normal / large
    #[serde(default = "default_font_scale")]
    pub font_scale: String,
    /// 主题：system / light / dark
    #[serde(default = "default_theme")]
    pub theme: String,
    /// 外部通讯录（global-mail 的 contacts.json），用于导入/导出
    #[serde(default)]
    pub external_contacts_path: String,
    /// 新邮件提醒
    #[serde(default = "default_true")]
    pub notifications: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            minimize_to_tray: true,
            // 默认开机自启（0.5.5 测试后用户要求）：不弹窗安静待托盘，MCP 首调不用等拉起
            autostart: true,
            reading_pane: default_reading_pane(),
            mark_read_on_open: true,
            mark_read_delay_ms: default_mark_read_delay_ms(),
            font_scale: default_font_scale(),
            theme: default_theme(),
            external_contacts_path: String::new(),
            notifications: true,
        }
    }
}

fn default_true() -> bool {
    true
}
fn default_reading_pane() -> String {
    "right".into()
}
fn default_mark_read_delay_ms() -> u64 {
    800
}
fn default_font_scale() -> String {
    "normal".into()
}
fn default_theme() -> String {
    "system".into()
}

impl Store {
    pub fn get_settings(&self) -> Result<AppSettings> {
        let conn = self.lock();
        let raw: Option<String> = conn
            .query_row("SELECT value FROM settings WHERE key='app'", [], |r| r.get(0))
            .optional()?;
        Ok(match raw {
            Some(s) => serde_json::from_str(&s)?,
            None => AppSettings::default(),
        })
    }

    pub fn save_settings(&self, s: &AppSettings) -> Result<()> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO settings(key, value) VALUES('app', ?)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [serde_json::to_string(s)?],
        )?;
        Ok(())
    }

    /// settings 表当 KV 用：在线备份的开关状态放这里（key='online'），
    /// 不进 AppSettings —— 恢复备份时偏好可以被覆盖，备份账号的绑定关系不能。
    pub fn get_kv(&self, key: &str) -> Result<Option<String>> {
        let conn = self.lock();
        Ok(conn
            .query_row("SELECT value FROM settings WHERE key=?1", [key], |r| r.get(0))
            .optional()?)
    }

    pub fn set_kv(&self, key: &str, value: &str) -> Result<()> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO settings(key, value) VALUES(?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            rusqlite::params![key, value],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_initializes_and_fts_text_works() {
        let store = Store::open_memory().unwrap();
        let v: String = store
            .lock()
            .query_row("SELECT fts_text('发票abc')", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, " 发  票 abc");
        assert!(store.get_settings().unwrap().minimize_to_tray);
    }
}
/// 测试用的最小账号。
#[cfg(test)]
pub(crate) mod testutil {
    use crate::model::{Account, Security, ServerConf, TlsMode};

    pub fn account() -> Account {
        Account {
            id: "a1".into(),
            email: "me@163.com".into(),
            display_name: "我".into(),
            label: "me".into(),
            provider: "163".into(),
            imap: ServerConf {
                host: "imap.163.com".into(),
                port: 993,
                security: Security::Ssl,
                username: String::new(),
            },
            smtp: ServerConf {
                host: "smtp.163.com".into(),
                port: 465,
                security: Security::Ssl,
                username: String::new(),
            },
            tls_mode: TlsMode::Strict,
            is_default: true,
            enabled: true,
            poll_interval_secs: 60,
            idle_enabled: true,
            initial_sync_days: 90,
            sort: 0,
            created_at: super::now(),
        }
    }
}
