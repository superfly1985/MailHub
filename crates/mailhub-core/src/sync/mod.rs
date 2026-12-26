//! 同步引擎：每个账号一个线程，独占一条 IMAP 长连接。
//!
//! 连接只在这里持有，界面和 MCP 都通过 [`SyncManager`] 发命令，
//! 这样网易这类限制频繁登录的服务商只会看到一条连接。

pub mod worker;

pub use worker::{store_full, Cmd, Ctx, SyncManager, WorkerHandle};
