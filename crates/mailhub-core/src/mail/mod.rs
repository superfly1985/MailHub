//! 协议层：IMAP / SMTP 客户端、TLS 连接、邮件解析与构造。
//!
//! 设计要点：
//! - TLS 走系统库（Windows 上是 SChannel），新浪等只支持老算法的服务器才能连上；
//! - 每个账号只保持一条 IMAP 长连接（网易限制频繁登录），IDLE 时可以被命令唤醒；
//! - 网易系登录后先发 `ID` 命令，否则打开信箱会报 "Unsafe Login"。

pub mod build;
pub mod imap;
pub mod mime;
pub mod smtp;
pub mod tls;
pub mod wake;
