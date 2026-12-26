//! MailHub 的 MCP 服务（stdio）。
//!
//! 自己不碰邮件服务器，所有能力都通过本机回环地址调 MailHub 主程序；
//! 主程序没在运行时把它拉起来。stdout 是 MCP 消息通道，日志一律走文件。

mod args;
mod fmt;
mod hub;
mod log;
mod support;
mod tools;

use std::sync::Arc;

use mailhub_core::config::AppPaths;
use rmcp::ServiceExt;

#[tokio::main]
async fn main() {
    let paths = match AppPaths::new() {
        Ok(p) => Arc::new(p),
        Err(e) => exit("找不到 MailHub 数据目录", &e),
    };
    log::init(&paths.log_dir);
    let hub = match hub::Hub::new(paths) {
        Ok(h) => Arc::new(h),
        Err(e) => exit("MCP 服务启动失败", &e),
    };
    let service = match tools::MailTools::new(hub).serve(rmcp::transport::stdio()).await {
        Ok(s) => s,
        Err(e) => exit("MCP 服务启动失败", &e),
    };
    // 宿主关掉 stdin（agent 会话结束）时返回，进程随之退出
    if let Err(e) = service.waiting().await {
        log::warn("serve", e);
    }
}

fn exit(what: &str, e: &impl std::fmt::Display) -> ! {
    eprintln!("mailhub-mcp: {what}: {e}");
    std::process::exit(1);
}
