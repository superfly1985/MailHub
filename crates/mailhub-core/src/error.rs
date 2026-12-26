use serde::{Deserialize, Serialize};
use thiserror::Error;

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// 错误类别：前端据此决定提示样式和处理建议，不用去匹配错误文本。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    General,
    /// 授权码错误、服务未开启、账号被拒
    Auth,
    /// 登录过于频繁，稍后重试即可
    RateLimited,
    /// 证书校验失败（常见于网易节点池证书不匹配、企业自签证书）
    Cert,
    /// 断网、超时、DNS 失败
    Network,
    /// 服务器返回了协议错误
    Protocol,
    /// 本地配置不完整
    Config,
    /// 账号当前没有连接
    Offline,
    Cancelled,
    NotFound,
    Db,
}

#[derive(Debug, Error)]
pub enum Error {
    #[error("{0}")]
    General(String),
    #[error("{0}")]
    Auth(String),
    #[error("{0}")]
    RateLimited(String),
    #[error("{0}")]
    Cert(String),
    #[error("{0}")]
    Network(String),
    #[error("{0}")]
    Protocol(String),
    #[error("{0}")]
    Config(String),
    #[error("{0}")]
    Cancelled(String),
    #[error("{0}")]
    Offline(String),
    #[error("邮件不存在（可能已被删除）")]
    MessageNotFound,
    #[error("{0}")]
    NotFound(String),
    #[error("账号不存在: {0}")]
    AccountNotFound(String),
    #[error("附件不存在: {0}")]
    AttachmentNotFound(i64),
    #[error("数据库错误: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("{0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("读写系统凭据库失败: {0}")]
    Secret(String),
}

impl Error {
    pub fn general(msg: impl Into<String>) -> Self {
        Error::General(msg.into())
    }
    pub fn auth(msg: impl Into<String>) -> Self {
        Error::Auth(msg.into())
    }
    pub fn config(msg: impl Into<String>) -> Self {
        Error::Config(msg.into())
    }
    pub fn network(msg: impl Into<String>) -> Self {
        Error::Network(msg.into())
    }
    pub fn protocol(msg: impl Into<String>) -> Self {
        Error::Protocol(msg.into())
    }
    pub fn cert(msg: impl Into<String>) -> Self {
        Error::Cert(msg.into())
    }
    pub fn offline(msg: impl Into<String>) -> Self {
        Error::Offline(msg.into())
    }

    pub fn kind(&self) -> ErrorKind {
        match self {
            Error::General(_) | Error::Json(_) => ErrorKind::General,
            Error::Auth(_) => ErrorKind::Auth,
            Error::RateLimited(_) => ErrorKind::RateLimited,
            Error::Cert(_) => ErrorKind::Cert,
            Error::Network(_) => ErrorKind::Network,
            Error::Protocol(_) => ErrorKind::Protocol,
            Error::Config(_) => ErrorKind::Config,
            Error::Offline(_) => ErrorKind::Offline,
            Error::Cancelled(_) => ErrorKind::Cancelled,
            Error::MessageNotFound | Error::NotFound(_) | Error::AccountNotFound(_) | Error::AttachmentNotFound(_) => {
                ErrorKind::NotFound
            }
            Error::Db(_) => ErrorKind::Db,
            Error::Io(_) | Error::Secret(_) => ErrorKind::General,
        }
    }

    /// 把底层 I/O 错误归类成"断网"类，供同步线程决定重连间隔。
    pub fn is_connection_lost(&self) -> bool {
        match self {
            Error::Network(_) | Error::Offline(_) => true,
            Error::Io(e) => matches!(
                e.kind(),
                std::io::ErrorKind::UnexpectedEof
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::TimedOut
                    | std::io::ErrorKind::WouldBlock
            ),
            _ => false,
        }
    }
}

/// 让 Tauri 命令和本地 HTTP 接口用统一的 JSON 形态返回错误。
impl Serialize for Error {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut s = serializer.serialize_struct("Error", 2)?;
        s.serialize_field("kind", &self.kind())?;
        s.serialize_field("message", &self.to_string())?;
        s.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_mapping() {
        assert_eq!(Error::auth("x").kind(), ErrorKind::Auth);
        assert_eq!(Error::from(rusqlite::Error::InvalidQuery).kind(), ErrorKind::Db);
    }

    #[test]
    fn serializes_to_json_object() {
        let json = serde_json::to_value(Error::auth("授权码错误")).unwrap();
        assert_eq!(json["kind"], "auth");
        assert_eq!(json["message"], "授权码错误");
    }
}
