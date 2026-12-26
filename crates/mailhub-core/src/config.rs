use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// 存储位置指针：放在默认目录（`%LOCALAPPDATA%\MailHub`），指向实际的数据目录。
/// `migrate` 是用户在设置里确认过的迁移标记，启动时完成迁移后由程序置回 false。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataLocation {
    pub dir: String,
    #[serde(default)]
    pub migrate: bool,
}

const LOCATION_FILE: &str = "data-location.json";

/// 指针文件永远在默认目录，这样不管数据目录搬到哪都能找回来
pub fn default_root() -> Result<PathBuf> {
    Ok(dirs::data_local_dir()
        .ok_or_else(|| Error::general("无法确定本地数据目录"))?
        .join("MailHub"))
}

pub fn read_data_location(default_root: &Path) -> Option<DataLocation> {
    let text = std::fs::read_to_string(default_root.join(LOCATION_FILE)).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn write_data_location(default_root: &Path, loc: &DataLocation) -> Result<()> {
    std::fs::create_dir_all(default_root)
        .map_err(|e| Error::general(format!("写存储位置失败 {}: {e}", default_root.display())))?;
    std::fs::write(default_root.join(LOCATION_FILE), serde_json::to_string_pretty(loc)?)?;
    Ok(())
}

/// MailHub 本地数据目录。默认 `%LOCALAPPDATA%\MailHub`，
/// 测试或便携场景可用环境变量 `MAILHUB_DATA_DIR` 覆盖；
/// 用户在设置里改过存储位置时，读默认目录里的指针文件跟过去。
#[derive(Debug, Clone)]
pub struct AppPaths {
    pub root: PathBuf,
    pub db: PathBuf,
    /// 原始邮件（.eml）缓存
    pub mail_dir: PathBuf,
    /// 从邮件里提取出来的附件
    pub files_dir: PathBuf,
    pub tmp_dir: PathBuf,
    pub log_dir: PathBuf,
    /// MCP 进程用来找到主进程的运行时信息（端口 + 令牌）
    pub runtime: PathBuf,
}

impl AppPaths {
    pub const DEFAULT_HTTP_PORT: u16 = 41965;

    pub fn new() -> Result<Self> {
        if let Some(p) = std::env::var_os("MAILHUB_DATA_DIR") {
            return Self::with_root(PathBuf::from(p));
        }
        let default = default_root()?;
        let pointed = read_data_location(&default)
            .map(|loc| PathBuf::from(loc.dir))
            .filter(|d| d.is_absolute() && *d != default);
        match pointed {
            Some(dir) => match Self::with_root(dir) {
                Ok(p) => Ok(p),
                // 指针指向的目录现在打不开（比如移动硬盘没插）：退回默认目录，别把程序卡死在启动
                Err(_) => Self::with_root(default),
            },
            None => Self::with_root(default),
        }
    }

    pub fn with_root(root: PathBuf) -> Result<Self> {
        let paths = Self {
            db: root.join("mailhub.db"),
            mail_dir: root.join("mail"),
            files_dir: root.join("files"),
            tmp_dir: root.join("tmp"),
            log_dir: root.join("logs"),
            runtime: root.join("runtime.json"),
            root,
        };
        for dir in [
            &paths.root,
            &paths.mail_dir,
            &paths.files_dir,
            &paths.tmp_dir,
            &paths.log_dir,
        ] {
            std::fs::create_dir_all(dir)
                .map_err(|e| Error::general(format!("创建数据目录失败 {}: {e}", dir.display())))?;
        }
        Ok(paths)
    }

    /// 某封邮件的原始缓存路径。路径只用 id，避免邮件头里的文件名进入磁盘路径。
    pub fn eml_path(&self, account_id: &str, id: i64) -> PathBuf {
        self.mail_dir.join(account_id).join(format!("{id}.eml"))
    }

    /// 附件落盘目录：按邮件 id 分目录，文件名做安全处理。
    pub fn attachment_dir(&self, message_id: i64) -> PathBuf {
        self.files_dir.join(message_id.to_string())
    }

    pub fn init_logging(&self) {
        static ONCE: OnceLock<()> = OnceLock::new();
        ONCE.get_or_init(|| {
            let appender = tracing_appender::rolling::Builder::new()
                .rotation(tracing_appender::rolling::Rotation::DAILY)
                .max_log_files(7)
                .filename_prefix("mailhub")
                .build(&self.log_dir)
                .expect("create log appender");
            let filter = tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,mailhub_core=debug,mailhub_app=debug"));
            tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_writer(appender)
                .with_ansi(false)
                .init();
        });
    }
}

/// 磁盘路径转成可读字符串，给前端展示。
pub fn display_path(p: &Path) -> String {
    p.to_string_lossy().trim_start_matches(r"\\?\").replace('\\', "/")
}

/// 把数据搬到指针指定的目录（用户在设置里确认过）。必须在打开数据库之前调用。
/// 源里没有的东西跳过，已在目标位置的也不动，所以中途失败后下次启动会接着搬。
pub fn migrate_if_requested() -> Result<()> {
    // 环境变量指定的目录（开发 / 自动化测试）不受指针控制
    if std::env::var_os("MAILHUB_DATA_DIR").is_some() {
        return Ok(());
    }
    let default = default_root()?;
    let Some(loc) = read_data_location(&default) else {
        return Ok(());
    };
    if !loc.migrate {
        return Ok(());
    }
    migrate_to(&default, Path::new(&loc.dir))?;
    if let Some(mut loc) = read_data_location(&default) {
        loc.migrate = false;
        write_data_location(&default, &loc)?;
    }
    Ok(())
}

/// 迁移的实际动作：逐项搬到新目录。日志和临时目录不搬，它们会在新位置自己长出来。
fn migrate_to(default: &Path, new_root: &Path) -> Result<()> {
    if new_root == default {
        return Ok(());
    }
    for name in ["mailhub.db", "mailhub.db-wal", "mailhub.db-shm", "mail", "files", "secrets.json"] {
        let from = default.join(name);
        match std::fs::metadata(&from) {
            Ok(meta) if meta.is_dir() => move_dir(&from, &new_root.join(name))?,
            Ok(_) => move_file(&from, &new_root.join(name))?,
            Err(_) => {}
        }
    }
    Ok(())
}

/// 同一盘符直接改名（瞬间完成）；跨盘符 rename 不行，就复制一份再删源
fn move_file(from: &Path, to: &Path) -> Result<()> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    std::fs::copy(from, to)?;
    std::fs::remove_file(from)?;
    Ok(())
}

fn move_dir(from: &Path, to: &Path) -> Result<()> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    copy_dir(from, to)?;
    std::fs::remove_dir_all(from)?;
    Ok(())
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// 数据目录里有多少字节（文件实占，不含目录本身）。展示和迁移确认框用
pub fn dir_size(root: &Path) -> u64 {
    fn walk(dir: &Path, total: &mut u64) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                walk(&entry.path(), total);
            } else {
                *total += meta.len();
            }
        }
    }
    let mut total = 0;
    walk(root, &mut total);
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_directories() {
        let tmp = tempfile::tempdir().unwrap();
        let p = AppPaths::with_root(tmp.path().join("data")).unwrap();
        assert!(p.mail_dir.is_dir());
        assert!(p.db.ends_with("mailhub.db"));
    }

    #[test]
    fn migrates_data_and_consumes_flag() {
        let base = tempfile::tempdir().unwrap();
        let old = base.path().join("old");
        let new = base.path().join("new").join("deep");
        std::fs::create_dir_all(old.join("mail")).unwrap();
        std::fs::write(old.join("mailhub.db"), b"db-bytes").unwrap();
        std::fs::write(old.join("mail").join("1.eml"), b"eml").unwrap();
        write_data_location(&old, &DataLocation { dir: new.to_string_lossy().into_owned(), migrate: true }).unwrap();

        migrate_to(&old, &new).unwrap();
        assert_eq!(std::fs::read(new.join("mailhub.db")).unwrap(), b"db-bytes");
        assert_eq!(std::fs::read(new.join("mail").join("1.eml")).unwrap(), b"eml");
        assert!(!old.join("mailhub.db").exists());
        assert!(new.join("mail").is_dir());

        // 再跑一遍是空操作（标记已被消费，条目已搬走）
        migrate_to(&old, &new).unwrap();
        assert_eq!(std::fs::read(new.join("mailhub.db")).unwrap(), b"db-bytes");
    }

    #[test]
    fn migrate_without_old_data_leaves_new_dir_untouched() {
        let base = tempfile::tempdir().unwrap();
        let old = base.path().join("old");
        let new = base.path().join("new");
        std::fs::create_dir_all(&old).unwrap();
        migrate_to(&old, &new).unwrap();
        assert!(!new.join("mailhub.db").exists());
    }
}
