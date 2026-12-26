//! MailHub 核心库。
//!
//! 桌面端（Tauri）和 MCP 服务都通过这一个库访问邮件能力，保证同一时刻
//! 只有 MailHub 主进程持有 IMAP 连接（网易等服务商限制频繁登录）。

pub mod address;
pub mod config;
pub mod db;
pub mod error;
pub mod http;
pub mod httpc;
pub mod mail;
pub mod mutf7;
pub mod providers;
pub mod search;
pub mod secret;
pub mod service;
pub mod sync;
pub mod text;

pub mod model;

pub use error::{Error, Result};
