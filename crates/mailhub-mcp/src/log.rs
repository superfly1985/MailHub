//! MCP 进程的运行日志：追加到 MailHub 数据目录的 `logs/mcp.log`。
//! stdout 是 MCP 的消息通道，任何调试信息都不能往那里写。

use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

static SINK: Mutex<Option<File>> = Mutex::new(None);

fn lock() -> std::sync::MutexGuard<'static, Option<File>> {
    SINK.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn init(dir: &Path) {
    if let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("mcp.log")) {
        *lock() = Some(f);
    }
}

/// 打不开日志文件就什么也不做，日志不能影响 MCP 本身
pub fn warn(context: &str, error: impl std::fmt::Display) {
    let line = format!("{} [{context}] {error}\n", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"));
    if let Some(f) = lock().as_mut() {
        let _ = f.write_all(line.as_bytes());
    }
}
