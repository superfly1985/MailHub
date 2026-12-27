//! 直接以 stdio 方式探测 `mailhub-mcp.exe`：initialize → tools/list，可选再调一次只读的
//! mail_accounts。探测只验证协议层和工具清单，不动任何邮件数据。

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{json, Value};

pub struct Probe {
    pub ok: bool,
    /// 服务端自报的版本（initialize 结果里的 serverInfo.version）
    pub version: String,
    pub tools: Vec<String>,
    /// `--live` 时用 mail_accounts 做只读冒烟的结果；None = 没测
    pub live_ok: Option<bool>,
    pub error: Option<String>,
}

const PROTO: &str = "2025-06-18";
const REQUIRED_TOOLS: [&str; 13] = ["mail_accounts", "mail_account_add", "mail_list", "mail_search", "mail_read", "mail_send", "mail_manage", "mail_contacts", "mail_groups", "mail_stats", "mail_sync", "mail_save_attachment", "mail_backup"];

fn missing_tools(tools: &[String]) -> Vec<&'static str> {
    REQUIRED_TOOLS.iter().copied().filter(|required| !tools.iter().any(|name| name == required)).collect()
}

pub fn probe(exe: &Path, live: bool) -> Probe {
    let mut cmd = Command::new(exe);
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    if !live {
        // 探测只是 initialize + tools/list，用不到真实数据目录；但 MCP 子进程启动时会
        // 初始化数据路径（logs/mcp.log、mail/files/tmp），不隔离的话 check/dry-run
        // 就会往安装目录里建这些目录，让「演练不写入」变得不准确（0.5.5 测试报告 P2-4）。
        // 临时目录一次一清，live 探测要连真实主程序，不能用假目录
        let scratch = std::env::temp_dir().join(format!("mailhub-probe-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&scratch);
        cmd.env("MAILHUB_DATA_DIR", &scratch);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return Probe { ok: false, version: String::new(), tools: Vec::new(), live_ok: None, error: Some(format!("无法启动 {}: {e}", exe.display())) }
        }
    };

    // stdout 的读放在独立线程里，主线程用带超时的 channel 收：进程不回话时不至于卡死
    let (tx, rx) = mpsc::channel::<String>();
    let mut stdout = child.stdout.take().expect("stdout 已设为 piped");
    std::thread::spawn(move || {
        let reader = BufReader::new(&mut stdout);
        for line in reader.lines() {
            match line {
                Ok(l) => {
                    if tx.send(l).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });

    let mut stdin = child.stdin.take().expect("stdin 已设为 piped");
    let mut send = |req: Value| -> Result<(), String> {
        stdin
            .write_all(format!("{req}\n").as_bytes())
            .and_then(|_| stdin.flush())
            .map_err(|e| format!("写请求失败: {e}"))
    };

    let result = (|| -> Result<Probe, String> {
        send(json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {
                "protocolVersion": PROTO,
                "capabilities": {},
                "clientInfo": { "name": "mailhub-onboard", "version": env!("CARGO_PKG_VERSION") },
            }
        }))?;
        send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))?;
        send(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}))?;

        let mut version = String::new();
        let mut tools: Vec<String> = Vec::new();
        let mut live_ok: Option<bool> = None;
        let mut live_sent = false;
        let deadline_init = Duration::from_secs(20);
        let deadline_list = Duration::from_secs(30);
        let deadline_live = Duration::from_secs(70);

        while tools.is_empty() || (live && live_ok.is_none()) {
            let wait = if version.is_empty() {
                deadline_init
            } else if live_ok.is_none() && live {
                deadline_live
            } else {
                deadline_list
            };
            let line = rx.recv_timeout(wait).map_err(|_| "等待 MCP 响应超时".to_string())?;
            let v: Value = serde_json::from_str(&line).map_err(|e| format!("响应不是 JSON: {e}"))?;
            match v["id"].as_i64() {
                Some(1) => {
                    version = v["result"]["serverInfo"]["version"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string();
                }
                Some(2) => {
                    tools = v["result"]["tools"]
                        .as_array()
                        .map(|list| {
                            list.iter()
                                .filter_map(|t| t["name"].as_str().map(str::to_string))
                                .collect()
                        })
                        .unwrap_or_default();
                    // 工具清单到手后补发只读实调；mail_accounts 不改任何数据，
                    // 首次调用可能顺带把 MailHub 主程序拉起来（后台托盘）
                    if live && !live_sent {
                        live_sent = true;
                        send(json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "mail_accounts", "arguments": {}}}))?;
                    }
                }
                Some(3) => {
                    live_ok = Some(v["result"]["isError"].as_bool() != Some(true));
                }
                _ => {}
            }
        }
        let missing = missing_tools(&tools);
        let error = (!missing.is_empty()).then(|| format!("缺少必需工具：{}", missing.join(", ")));
        Ok(Probe { ok: error.is_none(), version, tools, live_ok, error })
    })();

    // 探测对象是 MCP 子进程，直接结束它；它拉起的主程序托盘进程不受影响
    let _ = child.kill();
    let _ = child.wait();
    // 非 live 探测的隔离临时目录顺手清掉；live 探测没有建过临时目录
    if !live {
        let scratch = std::env::temp_dir().join(format!("mailhub-probe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&scratch);
    }
    match result {
        Ok(p) => p,
        Err(e) => Probe { ok: false, version: String::new(), tools: Vec::new(), live_ok: None, error: Some(e) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proto_matches_the_server() {
        // 和 mailhub-mcp 实现使用的协议版本保持一致；对不上时握手会失败
        assert_eq!(PROTO, "2025-06-18");
    }

    #[test]
    fn tool_list_must_contain_all_expected_tools() {
        assert_eq!(missing_tools(&[]).len(), REQUIRED_TOOLS.len());
        let all: Vec<String> = REQUIRED_TOOLS.iter().map(|name| (*name).to_string()).collect();
        assert!(missing_tools(&all).is_empty());
    }
}
