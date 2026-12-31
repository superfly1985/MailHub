//! 本地存储：SQLite + FTS5 全文索引。所有数据都在本机，不上传任何地方。

use std::collections::HashMap;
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
mod sync;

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
  enabled    INTEGER NOT NULL DEFAULT 1,
  updated_at INTEGER NOT NULL DEFAULT 0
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
  created_at INTEGER NOT NULL,
  sync_id    TEXT NOT NULL DEFAULT '',
  updated_at INTEGER NOT NULL DEFAULT 0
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
  updated_at   INTEGER NOT NULL,
  sync_id      TEXT NOT NULL DEFAULT ''
);

-- 跨设备同步的删除墓碑：实体删除后保留，压住其它设备旧快照里带回来的同一条数据
CREATE TABLE IF NOT EXISTS sync_tombstones(
  entity     TEXT NOT NULL,
  sync_id    TEXT NOT NULL,
  deleted_at INTEGER NOT NULL,
  PRIMARY KEY(entity, sync_id)
);

-- 其他电脑归类时本机还没同步到的邮件：等这封邮件入库后自动补上归类关系
CREATE TABLE IF NOT EXISTS pending_local_links(
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  message_id TEXT NOT NULL,
  folder_id  INTEGER NOT NULL REFERENCES local_folders(id) ON DELETE CASCADE,
  source     TEXT NOT NULL DEFAULT 'manual',
  added_at   INTEGER NOT NULL,
  PRIMARY KEY(account_id, message_id, folder_id)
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

/// 给修改时间/墓碑时间用：同一秒内连续改动也要严格大于旧时间，合并时新的才算赢
pub(crate) fn bump(prev: i64) -> i64 {
    let current = now();
    if current > prev {
        current
    } else {
        prev + 1
    }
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
        let _ = conn.execute("ALTER TABLE contacts ADD COLUMN updated_at INTEGER NOT NULL DEFAULT 0", []);
        let _ = conn.execute("ALTER TABLE local_folders ADD COLUMN sync_id TEXT NOT NULL DEFAULT ''", []);
        let _ = conn.execute("ALTER TABLE local_folders ADD COLUMN updated_at INTEGER NOT NULL DEFAULT 0", []);
        let _ = conn.execute("ALTER TABLE rules ADD COLUMN sync_id TEXT NOT NULL DEFAULT ''", []);
        // 老数据补同步 ID / 时间：本地文件夹和规则按随机 ID 参与跨设备同步，联系人把旧资料当作本次升级时写入
        for table in ["local_folders", "rules"] {
            let ids: Vec<i64> = {
                let mut stmt = conn.prepare(&format!("SELECT id FROM {table} WHERE sync_id = ''"))?;
                let rows = stmt
                    .query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                rows
            };
            for id in ids {
                let sync_id = uuid::Uuid::new_v4().simple().to_string();
                conn.execute(
                    &format!("UPDATE {table} SET sync_id = ?2 WHERE id = ?1"),
                    rusqlite::params![id, sync_id],
                )?;
            }
        }
        conn.execute(
            "UPDATE local_folders SET updated_at = created_at WHERE updated_at = 0",
            [],
        )?;
        let now = now();
        conn.execute(
            "UPDATE contacts SET updated_at = ?1 WHERE updated_at = 0",
            rusqlite::params![now],
        )?;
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

/// 设置局部更新：只带要改的字段，其余保持数据库里的最新值（界面保存用这个，避免整份表单覆盖别处刚改的字段）
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct SettingsPatch {
    pub minimize_to_tray: Option<bool>,
    pub autostart: Option<bool>,
    pub reading_pane: Option<String>,
    pub mark_read_on_open: Option<bool>,
    pub mark_read_delay_ms: Option<u64>,
    pub font_scale: Option<String>,
    pub theme: Option<String>,
    pub external_contacts_path: Option<String>,
    pub notifications: Option<bool>,
}

impl SettingsPatch {
    fn apply(self, s: &mut AppSettings) -> Vec<&'static str> {
        let mut changed = Vec::new();
        macro_rules! apply_field {
            ($name:literal, $field:ident) => {
                if let Some(v) = self.$field {
                    if s.$field != v {
                        s.$field = v;
                        changed.push($name);
                    }
                }
            };
        }
        apply_field!("minimize_to_tray", minimize_to_tray);
        apply_field!("autostart", autostart);
        apply_field!("reading_pane", reading_pane);
        apply_field!("mark_read_on_open", mark_read_on_open);
        apply_field!("mark_read_delay_ms", mark_read_delay_ms);
        apply_field!("font_scale", font_scale);
        apply_field!("theme", theme);
        apply_field!("external_contacts_path", external_contacts_path);
        apply_field!("notifications", notifications);
        changed
    }
}

/// 设置字段名用于记录每个字段最后修改时间；界面布局状态（分栏比例、折叠账号）只存本机，不在这里。
const SETTINGS_FIELDS: [&str; 9] = [
    "minimize_to_tray",
    "autostart",
    "reading_pane",
    "mark_read_on_open",
    "mark_read_delay_ms",
    "font_scale",
    "theme",
    "external_contacts_path",
    "notifications",
];

fn settings_changed(old: &AppSettings, new: &AppSettings) -> Vec<&'static str> {
    let mut out = Vec::new();
    if old.minimize_to_tray != new.minimize_to_tray {
        out.push("minimize_to_tray");
    }
    if old.autostart != new.autostart {
        out.push("autostart");
    }
    if old.reading_pane != new.reading_pane {
        out.push("reading_pane");
    }
    if old.mark_read_on_open != new.mark_read_on_open {
        out.push("mark_read_on_open");
    }
    if old.mark_read_delay_ms != new.mark_read_delay_ms {
        out.push("mark_read_delay_ms");
    }
    if old.font_scale != new.font_scale {
        out.push("font_scale");
    }
    if old.theme != new.theme {
        out.push("theme");
    }
    if old.external_contacts_path != new.external_contacts_path {
        out.push("external_contacts_path");
    }
    if old.notifications != new.notifications {
        out.push("notifications");
    }
    out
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

    /// 保存本机设置；和旧值对比，只给真正改动的字段打上新的修改时间戳，
    /// 多设备合并时按字段取较新的值，而不是整包互相覆盖。
    pub fn save_settings(&self, s: &AppSettings) -> Result<()> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let old_raw: Option<String> = tx
            .query_row("SELECT value FROM settings WHERE key='app'", [], |r| r.get(0))
            .optional()?;
        let old: AppSettings = old_raw
            .as_deref()
            .and_then(|raw| serde_json::from_str(raw).ok())
            .unwrap_or_default();
        let meta_raw: Option<String> = tx
            .query_row("SELECT value FROM settings WHERE key='app_meta'", [], |r| r.get(0))
            .optional()?;
        let mut meta: HashMap<String, i64> = meta_raw
            .as_deref()
            .and_then(|raw| serde_json::from_str(raw).ok())
            .unwrap_or_default();
        for field in settings_changed(&old, s) {
            let prev = meta.get(field).copied().unwrap_or(0);
            meta.insert(field.to_string(), bump(prev));
        }
        tx.execute(
            "INSERT INTO settings(key, value) VALUES('app', ?)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [serde_json::to_string(s)?],
        )?;
        tx.execute(
            "INSERT INTO settings(key, value) VALUES('app_meta', ?)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [serde_json::to_string(&meta)?],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// 只改 patch 里给出的字段，整段在事务里完成；返回最新设置
    pub fn patch_settings(&self, patch: SettingsPatch) -> Result<AppSettings> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let raw: Option<String> = tx
            .query_row("SELECT value FROM settings WHERE key='app'", [], |r| r.get(0))
            .optional()?;
        let mut current: AppSettings = raw
            .as_deref()
            .and_then(|raw| serde_json::from_str(raw).ok())
            .unwrap_or_default();
        let meta_raw: Option<String> = tx
            .query_row("SELECT value FROM settings WHERE key='app_meta'", [], |r| r.get(0))
            .optional()?;
        let mut meta: HashMap<String, i64> = meta_raw
            .as_deref()
            .and_then(|raw| serde_json::from_str(raw).ok())
            .unwrap_or_default();
        let changed = patch.apply(&mut current);
        for field in &changed {
            let prev = meta.get(*field).copied().unwrap_or(0);
            meta.insert((*field).to_string(), bump(prev));
        }
        if !changed.is_empty() {
            tx.execute(
                "INSERT INTO settings(key, value) VALUES('app', ?)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [serde_json::to_string(&current)?],
            )?;
            tx.execute(
                "INSERT INTO settings(key, value) VALUES('app_meta', ?)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [serde_json::to_string(&meta)?],
            )?;
        }
        tx.commit()?;
        Ok(current)
    }

    pub fn get_settings_meta(&self) -> Result<HashMap<String, i64>> {
        let conn = self.lock();
        let raw: Option<String> = conn
            .query_row("SELECT value FROM settings WHERE key='app_meta'", [], |r| r.get(0))
            .optional()?;
        Ok(raw
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_default())
    }

    /// 合并另一台设备的设置：`replace=true` 用于恢复备份文件（用户明确要拿回快照，
    /// 整份采用并带上它的字段时间戳）；否则云端合并按字段比较修改时间，较新的才覆盖本机。
    /// 老快照没有字段时间戳时保持旧的整份覆盖语义。
    pub fn merge_settings(
        &self,
        remote: &AppSettings,
        remote_meta: Option<&HashMap<String, i64>>,
        replace: bool,
    ) -> Result<AppSettings> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let old_raw: Option<String> = tx
            .query_row("SELECT value FROM settings WHERE key='app'", [], |r| r.get(0))
            .optional()?;
        let mut merged: AppSettings = old_raw
            .as_deref()
            .and_then(|raw| serde_json::from_str(raw).ok())
            .unwrap_or_default();
        let meta_raw: Option<String> = tx
            .query_row("SELECT value FROM settings WHERE key='app_meta'", [], |r| r.get(0))
            .optional()?;
        let mut meta: HashMap<String, i64> = meta_raw
            .as_deref()
            .and_then(|raw| serde_json::from_str(raw).ok())
            .unwrap_or_default();
        if replace {
            merged = remote.clone();
            let stamp = now();
            for field in SETTINGS_FIELDS {
                let ts = remote_meta
                    .and_then(|m| m.get(field).copied())
                    .unwrap_or(stamp);
                meta.insert(field.to_string(), ts);
            }
        } else {
            match remote_meta {
                None => {
                    // 老格式/老快照没有字段级时间：保留旧的整份覆盖语义
                    merged = remote.clone();
                    let stamp = now();
                    for field in SETTINGS_FIELDS {
                        meta.insert(field.to_string(), stamp);
                    }
                }
                Some(remote_ts_by_field) => {
                    macro_rules! merge_field {
                        ($name:literal, $field:ident) => {{
                            let remote_ts = remote_ts_by_field.get($name).copied().unwrap_or(0);
                            let local_ts = meta.get($name).copied().unwrap_or(0);
                            if remote_ts > local_ts {
                                merged.$field = remote.$field.clone();
                                meta.insert($name.to_string(), remote_ts);
                            }
                        }};
                    }
                    merge_field!("minimize_to_tray", minimize_to_tray);
                    merge_field!("autostart", autostart);
                    merge_field!("reading_pane", reading_pane);
                    merge_field!("mark_read_on_open", mark_read_on_open);
                    merge_field!("mark_read_delay_ms", mark_read_delay_ms);
                    merge_field!("font_scale", font_scale);
                    merge_field!("theme", theme);
                    merge_field!("external_contacts_path", external_contacts_path);
                    merge_field!("notifications", notifications);
                }
            }
        }
        tx.execute(
            "INSERT INTO settings(key, value) VALUES('app', ?)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [serde_json::to_string(&merged)?],
        )?;
        tx.execute(
            "INSERT INTO settings(key, value) VALUES('app_meta', ?)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [serde_json::to_string(&meta)?],
        )?;
        tx.commit()?;
        Ok(merged)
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

    /// 只有当前值仍等于 expected 时才清空；用于上传成功后清理“待同步”标记，
    /// 不会把上传期间新产生的改动标记误删
    pub fn clear_kv_if(&self, key: &str, expected: &str) -> Result<bool> {
        let conn = self.lock();
        let n = conn.execute(
            "DELETE FROM settings WHERE key = ?1 AND value = ?2",
            rusqlite::params![key, expected],
        )?;
        Ok(n > 0)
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

    #[test]
    fn migrates_old_db_and_backfills_sync_metadata() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("old.db");
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE contacts(id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL DEFAULT '', \
                   email TEXT NOT NULL UNIQUE COLLATE NOCASE, note TEXT NOT NULL DEFAULT '', \
                   grp TEXT NOT NULL DEFAULT '', source TEXT NOT NULL DEFAULT 'manual', \
                   hit_count INTEGER NOT NULL DEFAULT 0, first_seen INTEGER NOT NULL, last_seen INTEGER NOT NULL); \
                 CREATE TABLE local_folders(id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, \
                   parent_id INTEGER REFERENCES local_folders(id) ON DELETE CASCADE, created_at INTEGER NOT NULL); \
                 CREATE TABLE rules(id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, \
                   enabled INTEGER NOT NULL DEFAULT 1, sort INTEGER NOT NULL DEFAULT 0, \
                   conditions TEXT NOT NULL DEFAULT '{}', folder_ids TEXT NOT NULL DEFAULT '[]', \
                   active_since INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL); \
                 INSERT INTO contacts(name,email,first_seen,last_seen) VALUES('甲','a@x.com',10,10); \
                 INSERT INTO local_folders(name,created_at) VALUES('工作',10); \
                 INSERT INTO rules(name,created_at,updated_at) VALUES('规则',10,10);",
            )
            .unwrap();
        }
        let store = Store::open(&path).unwrap();
        let c = store.contact_by_email("a@x.com").unwrap().unwrap();
        assert!(c.enabled);
        assert!(c.updated_at > 0);
        let folders = store.sync_local_folders().unwrap();
        assert_eq!(folders.len(), 1);
        assert!(!folders[0].sync_id.is_empty());
        assert_eq!(folders[0].updated_at, 10);
        let rules = store.sync_rules().unwrap();
        assert_eq!(rules.len(), 1);
        assert!(!rules[0].sync_id.is_empty());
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
