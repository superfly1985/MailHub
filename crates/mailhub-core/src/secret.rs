//! 授权码存储：Windows 上进"凭据管理器"（和 Outlook 一样），不落明文文件。
//! 其它系统退回到数据目录里的一个仅本人可读的文件。
//! 设了环境变量 `MAILHUB_SECRET_FILE`（便携模式、自动化测试）就一律存到那个文件。

use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::config::AppPaths;
use crate::error::{Error, Result};

pub trait SecretStore: Send + Sync {
    fn get(&self, key: &str) -> Result<Option<String>>;
    fn set(&self, key: &str, value: &str) -> Result<()>;
    fn delete(&self, key: &str) -> Result<()>;
}

/// 一个账号的凭据。绝大多数服务商 IMAP/SMTP 共用同一个授权码；
/// 自定义服务器可以单独给 SMTP 一个密码。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AccountSecret {
    pub password: String,
    #[serde(default)]
    pub smtp_password: Option<String>,
}

impl AccountSecret {
    pub fn imap_password(&self) -> &str {
        &self.password
    }
    pub fn smtp_password(&self) -> &str {
        self.smtp_password.as_deref().unwrap_or(&self.password)
    }
}

pub fn key_for(account_id: &str) -> String {
    format!("account:{account_id}")
}

/// 不进系统凭据库：便携模式、自动化测试用。文件里是明文，只放只有本人可读的位置
pub fn new_store(paths: &AppPaths) -> Arc<dyn SecretStore> {
    if let Some(path) = std::env::var_os("MAILHUB_SECRET_FILE") {
        return Arc::new(FileStore { path: PathBuf::from(path) });
    }
    #[cfg(windows)]
    {
        let _ = paths;
        Arc::new(KeyringStore)
    }
    #[cfg(not(windows))]
    {
        Arc::new(FileStore {
            path: paths.root.join("secrets.json"),
        })
    }
}

#[cfg(windows)]
struct KeyringStore;

#[cfg(windows)]
impl SecretStore for KeyringStore {
    fn get(&self, key: &str) -> Result<Option<String>> {
        let entry = keyring::Entry::new("MailHub", key).map_err(secret_err)?;
        match entry.get_password() {
            Ok(v) => Ok(Some(v)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(secret_err(e)),
        }
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        keyring::Entry::new("MailHub", key)
            .map_err(secret_err)?
            .set_password(value)
            .map_err(secret_err)
    }

    fn delete(&self, key: &str) -> Result<()> {
        let entry = keyring::Entry::new("MailHub", key).map_err(secret_err)?;
        match entry.delete_credential() {
            Ok(()) => Ok(()),
            Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(secret_err(e)),
        }
    }
}

#[cfg(windows)]
fn secret_err(e: keyring::Error) -> Error {
    Error::Secret(e.to_string())
}

struct FileStore {
    path: PathBuf,
}

impl SecretStore for FileStore {
    fn get(&self, key: &str) -> Result<Option<String>> {
        let map = self.load()?;
        Ok(map.get(key).cloned())
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        let mut map = self.load()?;
        map.insert(key.to_string(), value.to_string());
        self.save(&map)
    }

    fn delete(&self, key: &str) -> Result<()> {
        let mut map = self.load()?;
        map.remove(key);
        self.save(&map)
    }
}

impl FileStore {
    fn load(&self) -> Result<std::collections::HashMap<String, String>> {
        if !self.path.exists() {
            return Ok(Default::default());
        }
        let raw = std::fs::read_to_string(&self.path)?;
        // 空文件（建了还没写入、或写一半断了）当空表处理，不能当成损坏：
        // serde_json 对空串报 EOF，会让所有账号操作跟着失败
        if raw.trim().is_empty() {
            return Ok(Default::default());
        }
        Ok(serde_json::from_str(&raw)?)
    }

    fn save(&self, map: &std::collections::HashMap<String, String>) -> Result<()> {
        std::fs::write(&self.path, serde_json::to_string_pretty(map)?)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }
}
