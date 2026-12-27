//! 卸载收尾清理（下版本随安装包生效，也可手动单独运行）：
//! 1. Windows 凭据管理器里 MailHub 存的条目（邮箱授权码、云端备份凭据）——卸载器原本从不清理，
//!    残留成孤立敏感凭据；
//! 2. 注册表 HKCU\Software\mailhub（安装器写状态用的，同样从不清理）；
//! 3. 用户数据目录——默认保留并明确告知位置，避免"卸载后目录看起来像残留"被误删（真实发生过）。
//!
//! 凭据条目名是 keyring 在 Windows 上的写法：`<键>.<服务名>`，服务名 MailHub 在结尾，
//! 例如 `account:5d34cb2db6e5.MailHub`、`cloud:token.MailHub`。所以按「以 .MailHub 结尾」过滤。

use std::path::{Path, PathBuf};

use serde_json::Value;

/// 数据目录里的已知数据项（库、邮件原文、附件、临时、日志、运行时、指针文件、FileStore 兜底）。
/// 清除数据时只删这些，绝不整目录递归——数据目录可能是用户自选的普通文件夹，里面可能有别人的文件。
const DATA_ITEMS: &[&str] = &[
    "mailhub.db",
    "mailhub.db-shm",
    "mailhub.db-wal",
    "mail",
    "files",
    "tmp",
    "logs",
    "runtime.json",
    "data-location.json",
    "secrets.json",
];

/// 匹配用的后缀（小写比较；keyring 写入的条目是 `<键>.<服务名>`，服务名 MailHub 在结尾）
pub const CRED_SUFFIX: &str = ".mailhub";
pub const REG_SUBKEY: &str = "Software\\mailhub";
pub const UNINSTALL_INFO_FILE: &str = "MailHub-uninstall-info.txt";

pub fn filter_mailhub_targets(names: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for n in names {
        if n.to_ascii_lowercase().ends_with(CRED_SUFFIX) && !out.iter().any(|e: &String| e == n) {
            out.push(n.clone());
        }
    }
    out
}

/// 枚举当前用户凭据管理器里的 MailHub 条目名。没有条目时返回空表。
/// CredEnumerateW 的过滤器按条目名结尾匹配，`*.MailHub` 只取 MailHub 的条目，
/// 不碰其他程序凭据的任何内容；只读 TargetName 用于过滤，不读任何密码内容。
pub fn credential_targets() -> Result<Vec<String>, String> {
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, ERROR_NO_MORE_ITEMS};
        use windows_sys::Win32::Security::Credentials::{
            CredEnumerateW, CredFree, CREDENTIALW,
        };
        unsafe {
            let mut count = 0u32;
            let mut creds: *mut *mut CREDENTIALW = std::ptr::null_mut();
            let filter = wide_string("*.MailHub");
            let ok = CredEnumerateW(filter.as_ptr(), 0, &mut count, &mut creds);
            if ok == 0 {
                let err = std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32;
                if err == ERROR_NOT_FOUND || err == ERROR_NO_MORE_ITEMS {
                    return Ok(Vec::new());
                }
                return Err(format!("枚举凭据管理器失败（错误码 {err}）"));
            }
            let mut names = Vec::new();
            for i in 0..count {
                let cred = *creds.add(i as usize);
                if !cred.is_null() && !(*cred).TargetName.is_null() {
                    names.push(pwstr_to_string((*cred).TargetName));
                }
            }
            CredFree(creds as *const c_void);
            // API 的结尾匹配按理只给 MailHub 条目，这里再过滤一道兜底
            Ok(filter_mailhub_targets(&names))
        }
    }
    #[cfg(not(windows))]
    {
        Ok(Vec::new())
    }
}

/// 删除给定凭据条目，返回（成功数，失败清单）。
pub fn delete_credentials(targets: &[String]) -> (usize, Vec<String>) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Security::Credentials::{CredDeleteW, CRED_TYPE_GENERIC};
        let mut ok = 0;
        let mut failed = Vec::new();
        for t in targets {
            let wide = wide_string(t);
            unsafe {
                if CredDeleteW(wide.as_ptr(), CRED_TYPE_GENERIC, 0) != 0 {
                    ok += 1;
                } else {
                    let err = std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32;
                    failed.push(format!("{t}（错误码 {err}）"));
                }
            }
        }
        (ok, failed)
    }
    #[cfg(not(windows))]
    {
        (0, targets.to_vec())
    }
}

/// 注册表 HKCU\Software\mailhub 是否存在（供演练展示）
pub fn registry_present() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Registry::{
            RegCloseKey, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
        };
        unsafe {
            let mut hkey: HKEY = std::ptr::null_mut();
            let wide = wide_string(REG_SUBKEY);
            let status = RegOpenKeyExW(HKEY_CURRENT_USER, wide.as_ptr(), 0, KEY_READ, &mut hkey);
            if status == 0 {
                RegCloseKey(hkey);
                true
            } else {
                false
            }
        }
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// 开机自启的注册表值是否存在（供演练展示）
pub fn autostart_present() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Registry::{
            RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE,
        };
        unsafe {
            let mut hkey: HKEY = std::ptr::null_mut();
            let wide_key = wide_string("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
            if RegOpenKeyExW(HKEY_CURRENT_USER, wide_key.as_ptr(), 0, KEY_QUERY_VALUE, &mut hkey) != 0 {
                return false;
            }
            let wide_val = wide_string("MailHub");
            let mut size = 0u32;
            let status = RegQueryValueExW(hkey, wide_val.as_ptr(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), &mut size);
            RegCloseKey(hkey);
            status == 0
        }
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// 删除开机自启的注册表项（HKCU ...Run 下的 MailHub 值，tauri-plugin-autostart 写的）。
/// 没有就按成功处理。
pub fn remove_autostart() -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Registry::{
            RegCloseKey, RegDeleteValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
        };
        const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
        unsafe {
            let mut hkey: HKEY = std::ptr::null_mut();
            let wide_key = wide_string(RUN_KEY);
            let status = RegOpenKeyExW(HKEY_CURRENT_USER, wide_key.as_ptr(), 0, KEY_SET_VALUE, &mut hkey);
            if status != 0 {
                // Run 键本身不存在 = 从来没设过自启
                return Ok(());
            }
            let wide_val = wide_string("MailHub");
            let deleted = RegDeleteValueW(hkey, wide_val.as_ptr());
            RegCloseKey(hkey);
            if deleted == 0 || std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32 == 2 {
                Ok(())
            } else {
                Err(format!("删除开机自启注册表值失败（错误码 {}）", std::io::Error::last_os_error()))
            }
        }
    }
    #[cfg(not(windows))]
    {
        Ok(())
    }
}

/// 删除注册表 HKCU\Software\mailhub 整棵树；键不存在时按成功处理。
pub fn remove_registry() -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Registry::{RegDeleteTreeW, HKEY_CURRENT_USER};
        unsafe {
            let wide = wide_string(REG_SUBKEY);
            let status = RegDeleteTreeW(HKEY_CURRENT_USER, wide.as_ptr());
            if status == 0 {
                return Ok(());
            }
            let err = std::io::Error::last_os_error().raw_os_error().unwrap_or(0) as u32;
            if err == 2 {
                // ERROR_FILE_NOT_FOUND：本来就没有，等于清理完成
                return Ok(());
            }
            Err(format!("删除注册表 {REG_SUBKEY} 失败（错误码 {err}）"))
        }
    }
    #[cfg(not(windows))]
    {
        Ok(())
    }
}

/// 默认数据根目录：%LOCALAPPDATA%\MailHub（与客户端 config.rs 的 default_root 同口径）
pub fn default_data_root() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("MailHub")
}

/// 真实数据目录：与客户端 AppPaths::new() 同口径——
/// MAILHUB_DATA_DIR 环境变量优先；否则读默认目录里的 data-location.json 指针；都没有就是默认目录。
pub fn data_root(install_home: &Path) -> PathBuf {
    if let Some(p) = std::env::var_os("MAILHUB_DATA_DIR") {
        return PathBuf::from(p);
    }
    let default = if install_home.is_absolute() && install_home.is_dir() {
        install_home.to_path_buf()
    } else {
        default_data_root()
    };
    if let Ok(text) = std::fs::read_to_string(default.join("data-location.json")) {
        if let Ok(v) = serde_json::from_str::<Value>(&text) {
            if let Some(dir) = v["dir"].as_str() {
                let d = PathBuf::from(dir);
                if d.is_absolute() && d != default {
                    return d;
                }
            }
        }
    }
    default
}

/// 清除数据目录：只删已知数据项，目录里剩下的不是 MailHub 的东西（比如用户自选目录里的其他文件）。
/// 数据外置时顺手把默认目录里指向它的指针文件也摘掉，免得下次装上还指着已删除的目录。
/// 返回删除的数据项清单。
pub fn purge_data(root: &Path, default_root: &Path) -> Result<Vec<String>, String> {
    let is_default = root == default_root;
    let mut removed = Vec::new();
    for name in DATA_ITEMS {
        let path = root.join(name);
        if !path.exists() {
            continue;
        }
        let result = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        if let Err(e) = result {
            // 文件被占用（程序还没退干净）时直接报错，别静默留一半
            return Err(format!("删除 {} 失败：{e}", path.display()));
        }
        removed.push(name.to_string());
    }
    if !is_default {
        // 外置目录是纯数据目录，清空后把空壳目录也摘掉；默认目录的指针文件一并删掉
        let empty = std::fs::read_dir(root)
            .map(|mut it| it.next().is_none())
            .unwrap_or(true);
        if empty {
            std::fs::remove_dir(root)
                .map_err(|e| format!("删除目录 {} 失败：{e}", root.display()))?;
        }
        let pointer = default_root.join("data-location.json");
        if pointer.exists() {
            std::fs::remove_file(&pointer)
                .map_err(|e| format!("删除 {} 失败：{e}", pointer.display()))?;
            removed.push("data-location.json（默认目录的指针）".to_string());
        }
    }
    Ok(removed)
}

/// 保留数据时写一份说明到 %TEMP%，卸载界面一闪而过、静默卸载更没有窗口，靠这个文件告知位置。
pub fn write_uninstall_info(root: &Path) -> Result<PathBuf, String> {
    let path = std::env::temp_dir().join(UNINSTALL_INFO_FILE);
    let content = format!(
        "MailHub 已卸载。\r\n\
         \r\n\
         用户数据已保留（邮件库、邮件原文、附件都在里面），位置：\r\n  {}\r\n\
         如需彻底删除，手动删除该目录即可；如需继续使用，重新安装 MailHub 后在设置里把存储位置指回这里。\r\n\
         \r\n\
         邮箱授权码等凭据已随卸载从 Windows 凭据管理器清除，重装后需要重新录入（mail_account_add）。\r\n",
        root.display()
    );
    std::fs::write(&path, content).map_err(|e| format!("写 {} 失败：{e}", path.display()))?;
    Ok(path)
}

#[cfg(windows)]
fn pwstr_to_string(p: *const u16) -> String {
    let mut len = 0usize;
    unsafe {
        while *p.add(len) != 0 {
            len += 1;
        }
    }
    let slice = unsafe { std::slice::from_raw_parts(p, len) };
    String::from_utf16_lossy(slice)
}

#[cfg(windows)]
fn wide_string(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_matches_only_mailhub_suffix() {
        let names = vec![
            "account:5d34cb2db6e5.MailHub".to_string(),
            "cloud:token.MailHub".to_string(),
            "cloud:password.MailHub".to_string(),
            "git@https://github.com".to_string(),
            "MailHub.account:xxx".to_string(), // 反例：服务名在前，keyring 的写法不在前面
            "account:xxx.mailhub".to_string(), // 大小写不敏感
        ];
        let got = filter_mailhub_targets(&names);
        assert_eq!(
            got,
            vec![
                "account:5d34cb2db6e5.MailHub".to_string(),
                "cloud:token.MailHub".to_string(),
                "cloud:password.MailHub".to_string(),
                "account:xxx.mailhub".to_string(),
            ]
        );
    }

    #[test]
    fn filter_dedupes_and_passes_empty() {
        let names = vec!["a.MailHub".to_string(), "a.MailHub".to_string()];
        assert_eq!(filter_mailhub_targets(&names), vec!["a.MailHub".to_string()]);
        assert!(filter_mailhub_targets(&[]).is_empty());
    }

    #[test]
    fn data_root_follows_pointer_file() {
        let tmp = std::env::temp_dir().join(format!("mh-cleanup-test-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(
            tmp.join("data-location.json"),
            r#"{"dir":"D:\\mail文件夹"}"#,
        )
        .unwrap();
        assert_eq!(data_root(&tmp), PathBuf::from("D:\\mail文件夹"));
        std::fs::write(tmp.join("data-location.json"), r#"{"dir":"相对路径"}"#).unwrap();
        assert_eq!(data_root(&tmp), tmp);
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn data_root_empty_dir_is_its_own_data_dir() {
        // 空目录且没有指针文件：数据目录就是目录本身（不依赖机器上有没有真实的 MailHub 指针）
        let empty = std::env::temp_dir().join(format!("mh-cleanup-empty-{}", std::process::id()));
        std::fs::create_dir_all(&empty).unwrap();
        assert_eq!(data_root(&empty), empty);
        std::fs::remove_dir(&empty).unwrap();
    }

    #[test]
    fn purge_only_touches_known_data_items() {
        let tmp = std::env::temp_dir().join(format!("mh-cleanup-purge-{}", std::process::id()));
        let root = tmp.join("data");
        std::fs::create_dir_all(root.join("mail")).unwrap();
        std::fs::create_dir_all(root.join("keep")).unwrap();
        std::fs::write(root.join("mailhub.db"), "x").unwrap();
        std::fs::write(root.join("别的文件.txt"), "x").unwrap();
        let removed = purge_data(&root, &root).unwrap();
        assert!(removed.contains(&"mailhub.db".to_string()));
        assert!(removed.contains(&"mail".to_string()));
        assert!(root.join("keep").exists(), "未知目录不能删");
        assert!(root.join("别的文件.txt").exists(), "未知文件不能删");
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn purge_external_root_removes_empty_shell_and_pointer() {
        let tmp = std::env::temp_dir().join(format!("mh-cleanup-shell-{}", std::process::id()));
        let default = tmp.join("install");
        let root = tmp.join("mail文件夹");
        std::fs::create_dir_all(&default).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("mailhub.db"), "x").unwrap();
        std::fs::write(default.join("data-location.json"), r#"{"dir":"x"}"#).unwrap();
        let removed = purge_data(&root, &default).unwrap();
        assert!(!root.exists(), "清空后的纯数据目录要摘掉空壳");
        assert!(!default.join("data-location.json").exists(), "默认目录的指针要摘掉");
        assert!(removed.iter().any(|r| r.contains("指针")));
        std::fs::remove_dir_all(&tmp).unwrap();
    }
}
