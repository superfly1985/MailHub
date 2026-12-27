//! 从官方下载源获取安装包：latest.json 是发布脚本生成的清单（版本 + 安装包地址 + SHA-256）。
//! 校验方式只有一种：下载文件的实际 SHA-256 必须与清单一致，不一致就拒绝安装。

use std::path::PathBuf;
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};

const LATEST_URL: &str = "https://mailhub-backup.meta-qa.cn/downloads/latest.json";

#[derive(Deserialize)]
pub struct Manifest {
    pub version: String,
    pub platforms: std::collections::BTreeMap<String, PlatformEntry>,
}

#[derive(Deserialize)]
pub struct PlatformEntry {
    pub url: String,
    /// 发布清单里登记的安装包 SHA-256；没有就不允许安装
    pub sha256: Option<String>,
}

/// 十六进制小写 SHA-256
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn verify_sha256(bytes: &[u8], expected: &str) -> Result<(), String> {
    let actual = sha256_hex(bytes);
    if actual != expected.trim().to_ascii_lowercase() {
        return Err(format!(
            "安装包 SHA-256 与官方清单不一致（实际 {actual}），拒绝安装"
        ));
    }
    Ok(())
}

pub fn latest() -> Result<Manifest, String> {
    let resp = reqwest::blocking::Client::builder()
        // 只信官方下载源，系统代理可能拦不住内网机器，直接绕开代理
        .no_proxy()
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())?
        .get(LATEST_URL)
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("获取版本信息失败（{LATEST_URL}）: {e}"))?;
    resp.json().map_err(|e| format!("版本信息解析失败: {e}"))
}

/// 下载安装包并核对清单 SHA-256，通过后写入临时目录。返回本地安装包路径，由调用方启动安装。
pub fn download_verified(
    url: &str,
    expected_sha256: Option<&str>,
    version: &str,
) -> Result<PathBuf, String> {
    if !url.starts_with("https://mailhub-backup.meta-qa.cn/downloads/") {
        return Err("拒绝从非 MailHub 官方下载地址安装".to_string());
    }
    let Some(expected) = expected_sha256 else {
        return Err("官方清单没有登记安装包 SHA-256，拒绝安装".to_string());
    };
    let temp = std::env::temp_dir().join(format!("MailHub_{version}_setup.exe"));
    let resp = reqwest::blocking::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())?
        .get(url)
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("下载安装包失败: {e}"))?;
    let bytes = resp.bytes().map_err(|e| format!("下载中断: {e}"))?;
    verify_sha256(&bytes, expected)?;
    std::fs::write(&temp, &bytes).map_err(|e| format!("写 {} 失败: {e}", temp.display()))?;
    Ok(temp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_verification_accepts_matching_and_rejects_changed_bytes() {
        // "test" 的 SHA-256
        let expected = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
        assert!(verify_sha256(b"test", expected).is_ok());
        assert!(verify_sha256(b"Test", expected).is_err());
        assert!(verify_sha256(b"test", "").is_err());
    }

    #[test]
    fn download_refuses_non_official_urls() {
        let err = download_verified(
            "https://example.com/MailHub_9.9.9_x64-setup.exe",
            Some("00"),
            "9.9.9",
        )
        .unwrap_err();
        assert!(err.contains("非 MailHub 官方下载地址"));
    }

    #[test]
    fn download_refuses_manifest_without_sha256() {
        let err = download_verified(
            "https://mailhub-backup.meta-qa.cn/downloads/MailHub_9.9.9_x64-setup.exe",
            None,
            "9.9.9",
        )
        .unwrap_err();
        assert!(err.contains("SHA-256"));
    }

    #[test]
    fn live_release_sha256_matches_when_enabled() {
        if std::env::var_os("MAILHUB_LIVE_DOWNLOAD_TEST").is_none() {
            return;
        }
        let manifest = latest().expect("download current release manifest");
        let platform = manifest
            .platforms
            .get("windows-x86_64")
            .expect("Windows installer entry");
        let resp = reqwest::blocking::Client::builder()
            .no_proxy()
            .build()
            .expect("http client")
            .get(&platform.url)
            .send()
            .and_then(|r| r.error_for_status())
            .expect("download current installer");
        let bytes = resp.bytes().expect("read installer bytes");
        verify_sha256(&bytes, platform.sha256.as_deref().expect("manifest sha256"))
            .expect("live installer must match manifest SHA-256");
    }
}
