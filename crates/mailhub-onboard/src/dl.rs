//! 从官方下载源获取安装包：latest.json 是发布脚本生成的清单（版本 + 安装包地址）。

use std::path::PathBuf;
use std::time::Duration;

use serde::Deserialize;

const LATEST_URL: &str = "https://mailhub-backup.meta-qa.cn/downloads/latest.json";

#[derive(Deserialize)]
pub struct Manifest {
    pub version: String,
    pub platforms: std::collections::BTreeMap<String, PlatformEntry>,
}

#[derive(Deserialize)]
pub struct PlatformEntry {
    pub url: String,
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
pub fn download_and_launch(url: &str, version: &str) -> Result<PathBuf, String> {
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
    std::fs::write(&temp, &bytes).map_err(|e| format!("写 {} 失败: {e}", temp.display()))?;
    std::process::Command::new(&temp)
        .spawn()
        .map_err(|e| format!("启动安装向导失败: {e}"))?;
    Ok(temp)
}
