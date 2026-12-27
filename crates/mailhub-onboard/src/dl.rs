//! 从官方下载源获取安装包：latest.json 是发布脚本生成的清单（版本 + 安装包地址）。

use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use minisign_verify::{PublicKey, Signature};
use serde::Deserialize;

const LATEST_URL: &str = "https://mailhub-backup.meta-qa.cn/downloads/latest.json";
// Keep in sync with src-tauri/tauri.conf.json plugins.updater.pubkey.
const PUBLIC_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDBFNjUwNkJCQ0FGNDYxNTQKUldSVVlmVEt1d1psRGp4NDQ0TXJ4cVc4TjVJTDNnMmJLV1JOeE4vaVpXU0RIeU9JZFBzMjlpa3EK";

#[derive(Deserialize)]
pub struct Manifest {
    pub version: String,
    pub platforms: std::collections::BTreeMap<String, PlatformEntry>,
}

#[derive(Deserialize)]
pub struct PlatformEntry {
    pub url: String,
    pub signature: String,
}

fn verify_payload(bytes: &[u8], signature_text: &str, public_key_text: &str) -> Result<(), String> {
    let public_key =
        PublicKey::decode(public_key_text).map_err(|e| format!("解析内置公钥失败: {e}"))?;
    let signature =
        Signature::decode(signature_text).map_err(|e| format!("解析安装包签名失败: {e}"))?;
    public_key
        .verify(bytes, &signature, true)
        .map_err(|e| format!("安装包签名校验失败: {e}"))
}

fn verify_installer(bytes: &[u8], encoded_signature: &str) -> Result<(), String> {
    let public_key_text = STANDARD
        .decode(PUBLIC_KEY)
        .map_err(|e| format!("内置公钥格式错误: {e}"))?;
    let public_key_text =
        std::str::from_utf8(&public_key_text).map_err(|e| format!("内置公钥不是 UTF-8: {e}"))?;

    let signature_text = STANDARD
        .decode(encoded_signature.trim())
        .map_err(|e| format!("下载清单中的签名编码错误: {e}"))?;
    let signature_text =
        std::str::from_utf8(&signature_text).map_err(|e| format!("签名不是 UTF-8: {e}"))?;
    verify_payload(bytes, signature_text, public_key_text)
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

/// 下载安装包到临时目录并启动安装向导。装完需要重新运行接入命令继续配置。
pub fn download_and_launch(
    url: &str,
    signature: &str,
    version: &str,
    install_dir: &Path,
) -> Result<PathBuf, String> {
    if !url.starts_with("https://mailhub-backup.meta-qa.cn/downloads/") {
        return Err("拒绝从非 MailHub 官方下载地址安装".to_string());
    }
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
    verify_installer(&bytes, signature)?;
    std::fs::write(&temp, &bytes).map_err(|e| format!("写 {} 失败: {e}", temp.display()))?;
    let status = std::process::Command::new(&temp)
        .status()
        .map_err(|e| format!("启动安装向导失败: {e}"))?;
    if !status.success() {
        return Err(format!("安装向导失败，退出状态：{status}"));
    }
    for name in [
        "MailHub.exe",
        "bin/mailhub-mcp.exe",
        "bin/mailhub-onboard.exe",
    ] {
        if !install_dir.join(name).is_file() {
            return Err(format!(
                "安装向导已退出，但找不到 {}；请检查安装结果",
                install_dir.join(name).display()
            ));
        }
    }
    Ok(temp)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_PUBLIC_KEY: &str = "untrusted comment: minisign public key E7620F1842B4E81F\nRWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";
    const TEST_SIGNATURE: &str = "untrusted comment: signature from minisign secret key\nRWQf6LRCGA9i59SLOFxz6NxvASXDJeRtuZykwQepbDEGt87ig1BNpWaVWuNrm73YiIiJbq71Wi+dP9eKL8OC351vwIasSSbXxwA=\ntrusted comment: timestamp:1555779966\tfile:test\nQtKMXWyYcwdpZAlPF7tE2ENJkRd1ujvKjlj1m9RtHTBnZPa5WKU5uWRs5GoP5M/VqE81QFuMKI5k/SfNQUaOAA==";

    #[test]
    fn embedded_public_key_matches_updater_config() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../../../src-tauri/tauri.conf.json")).unwrap();
        assert_eq!(config["plugins"]["updater"]["pubkey"], PUBLIC_KEY);
    }

    #[test]
    fn minisign_accepts_valid_bytes_and_rejects_changed_bytes() {
        assert!(verify_payload(b"test", TEST_SIGNATURE, TEST_PUBLIC_KEY).is_ok());
        assert!(verify_payload(b"Test", TEST_SIGNATURE, TEST_PUBLIC_KEY).is_err());
    }

    #[test]
    fn live_release_signature_verifies_when_enabled() {
        if std::env::var_os("MAILHUB_LIVE_SIGNATURE_TEST").is_none() {
            return;
        }
        let manifest = latest().expect("download current release manifest");
        let platform = manifest
            .platforms
            .get("windows-x86_64")
            .expect("Windows installer entry");
        let bytes = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(60))
            .build()
            .expect("build HTTP client")
            .get(&platform.url)
            .send()
            .expect("download current installer")
            .error_for_status()
            .expect("installer download status")
            .bytes()
            .expect("read installer bytes");
        verify_installer(&bytes, &platform.signature).expect("verify current release signature");
    }
}
