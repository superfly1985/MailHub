//! 对外数据模型：数据库、Tauri 命令、本地 HTTP、MCP 都用这一套结构。

use serde::{Deserialize, Serialize};

use crate::address::Addr;
use crate::error::ErrorKind;

/// 连接加密方式
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Security {
    /// 端口上直接就是 TLS（993 / 465）
    #[default]
    Ssl,
    /// 明文连接后 STARTTLS（143 / 587）
    #[serde(rename = "starttls")]
    StartTls,
    /// 不加密，只给本机调试用
    None,
}

impl Security {
    pub fn as_str(&self) -> &'static str {
        match self {
            Security::Ssl => "ssl",
            Security::StartTls => "starttls",
            Security::None => "none",
        }
    }
    pub fn parse(s: &str) -> Security {
        match s {
            "starttls" => Security::StartTls,
            "none" => Security::None,
            _ => Security::Ssl,
        }
    }
}

/// 证书校验策略。
/// `Compat` 放宽主机名校验：网易 imap.163.com 是节点池，部分节点返回 `*.yeah.net` 证书。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TlsMode {
    #[default]
    Strict,
    Compat,
    /// 完全不校验证书，仅建议给公司自签服务器用
    Insecure,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ServerConf {
    pub host: String,
    pub port: u16,
    #[serde(default)]
    pub security: Security,
    /// 为空表示和登录邮箱相同
    #[serde(default)]
    pub username: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub email: String,
    /// 发件时显示的名字
    pub display_name: String,
    /// 侧栏显示的短名字，默认取邮箱
    pub label: String,
    pub provider: String,
    pub imap: ServerConf,
    pub smtp: ServerConf,
    pub tls_mode: TlsMode,
    pub is_default: bool,
    pub enabled: bool,
    pub poll_interval_secs: u32,
    pub idle_enabled: bool,
    /// 首次同步拉取最近多少天的邮件头
    pub initial_sync_days: u32,
    pub sort: i32,
    pub created_at: i64,
}

impl Account {
    pub fn imap_user(&self) -> &str {
        if self.imap.username.is_empty() {
            &self.email
        } else {
            &self.imap.username
        }
    }
    pub fn smtp_user(&self) -> &str {
        if self.smtp.username.is_empty() {
            &self.email
        } else {
            &self.smtp.username
        }
    }
}

/// 添加/修改账号时提交的内容。`auth_code` 为 None 表示不改动已保存的授权码。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AccountInput {
    pub id: Option<String>,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub auth_code: Option<String>,
    /// 自定义服务器可能 IMAP/SMTP 密码不同
    #[serde(default)]
    pub smtp_auth_code: Option<String>,
    #[serde(default)]
    pub imap: Option<ServerConf>,
    #[serde(default)]
    pub smtp: Option<ServerConf>,
    #[serde(default)]
    pub tls_mode: Option<TlsMode>,
    #[serde(default)]
    pub is_default: Option<bool>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub poll_interval_secs: Option<u32>,
    #[serde(default)]
    pub idle_enabled: Option<bool>,
    #[serde(default)]
    pub initial_sync_days: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AccountState {
    #[default]
    Offline,
    Connecting,
    Syncing,
    Idle,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AccountStatus {
    pub state: AccountState,
    pub message: Option<String>,
    pub kind: Option<ErrorKind>,
    pub last_sync: Option<i64>,
    pub syncing_folder: Option<String>,
    /// 本轮同步新到的邮件数
    pub new_messages: u32,
}

/// 账号 + 运行状态，列表接口直接返回它。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountView {
    #[serde(flatten)]
    pub account: Account,
    pub status: AccountStatus,
    pub unread: i64,
    pub has_password: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FolderRole {
    #[default]
    Other,
    Inbox,
    Sent,
    Drafts,
    Trash,
    Junk,
    Archive,
}

impl FolderRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            FolderRole::Inbox => "inbox",
            FolderRole::Sent => "sent",
            FolderRole::Drafts => "drafts",
            FolderRole::Trash => "trash",
            FolderRole::Junk => "junk",
            FolderRole::Archive => "archive",
            FolderRole::Other => "other",
        }
    }
    pub fn parse(s: &str) -> FolderRole {
        match s {
            "inbox" => FolderRole::Inbox,
            "sent" => FolderRole::Sent,
            "drafts" => FolderRole::Drafts,
            "trash" => FolderRole::Trash,
            "junk" => FolderRole::Junk,
            "archive" => FolderRole::Archive,
            _ => FolderRole::Other,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Folder {
    pub id: i64,
    pub account_id: String,
    /// IMAP 原始名称（可能是 mUTF-7），操作服务器时用它
    pub name: String,
    pub display_name: String,
    pub role: FolderRole,
    pub delimiter: String,
    pub total: i64,
    pub unread: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageSummary {
    pub id: i64,
    pub account_id: String,
    pub folder_id: i64,
    pub uid: Option<u32>,
    pub message_id: Option<String>,
    pub subject: String,
    pub from_name: String,
    pub from_email: String,
    pub to: Vec<Addr>,
    pub cc: Vec<Addr>,
    /// Date 头的时间（秒）
    pub date: Option<i64>,
    pub size: i64,
    pub unread: bool,
    pub starred: bool,
    pub draft: bool,
    pub answered: bool,
    pub forwarded: bool,
    pub has_attachments: bool,
    pub attachment_count: i32,
    pub snippet: String,
    /// 正文是否已在本地
    pub downloaded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_label: Option<String>,
    /// 发件人在通讯录里的分类标签（contacts.grp），不在通讯录就是 None；
    /// 已发送的邮件这里是第一个收件人的标签
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_tag: Option<String>,
    /// 发件人是本机自己的账号（自测件、账号互发），列表上显示「自己」片
    #[serde(default)]
    pub sender_is_self: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_role: Option<FolderRole>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Attachment {
    pub id: i64,
    pub message_id: i64,
    pub idx: i32,
    pub filename: String,
    pub content_type: String,
    pub size: i64,
    pub content_id: Option<String>,
    pub inline: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageDetail {
    #[serde(flatten)]
    pub summary: MessageSummary,
    pub bcc: Vec<Addr>,
    pub reply_to: Vec<Addr>,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    pub body_text: String,
    pub body_html: String,
    pub attachments: Vec<Attachment>,
    /// 原始邮件是否已完整缓存到本地（决定内嵌图片/附件能否离线打开）
    pub eml_available: bool,
    pub headers: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Contact {
    pub id: i64,
    pub name: String,
    pub email: String,
    pub note: String,
    #[serde(rename = "group")]
    pub group: String,
    /// manual = 手工添加；import = 导入/外部通讯录；auto = 从邮件往来自动收集
    pub source: String,
    pub hit_count: i64,
    pub first_seen: i64,
    pub last_seen: i64,
    /// 关掉后不再出现在写信联想（快速检索）里；老备份没这个字段，默认开着
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    /// 资料最后修改时间；自动收集只更新统计，不算资料修改
    #[serde(default)]
    pub updated_at: i64,
}

fn default_enabled() -> bool {
    true
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ContactInput {
    pub id: Option<i64>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub group: String,
}

/// 邮件组（用于群发的收件人集合），和联系人身上的标签（grp 字段）是两回事：
/// 标签只是联系人的一个属性，邮件组是独立实体、参与云端同步。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupMember {
    pub email: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MailGroup {
    pub id: String,
    /// 全局唯一：跨设备合并按名字对上
    pub name: String,
    pub members: Vec<GroupMember>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct MailGroupInput {
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub members: Vec<GroupMember>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DraftAttachment {
    pub path: String,
    pub name: String,
    pub size: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Draft {
    pub id: Option<i64>,
    pub account_id: String,
    pub to: Vec<Addr>,
    pub cc: Vec<Addr>,
    pub bcc: Vec<Addr>,
    pub subject: String,
    pub body_html: String,
    pub body_text: String,
    pub attachments: Vec<DraftAttachment>,
    pub in_reply_to: Option<String>,
    #[serde(default)]
    pub references: Vec<String>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct SendRequest {
    /// 不填用默认账号
    pub account_id: Option<String>,
    #[serde(default)]
    pub to: Vec<Addr>,
    #[serde(default)]
    pub cc: Vec<Addr>,
    #[serde(default)]
    pub bcc: Vec<Addr>,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub html: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub attachments: Vec<DraftAttachment>,
    #[serde(default)]
    pub in_reply_to: Option<String>,
    #[serde(default)]
    pub references: Vec<String>,
    /// 发送成功后删除对应草稿
    #[serde(default)]
    pub draft_id: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendResult {
    pub message_id: String,
    pub sent_at: i64,
    pub account_email: String,
    /// 服务器返回的排队编号，方便去服务商后台查
    pub smtp_response: Option<String>,
    /// 是否已存入"已发送"
    pub saved_to_sent: bool,
    pub warning: Option<String>,
}

/// 本地虚拟文件夹：只在本机归类邮件，不映射到服务器上的文件夹。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalFolder {
    pub id: i64,
    pub name: String,
    pub parent_id: Option<i64>,
    pub created_at: i64,
    pub message_count: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct LocalFolderInput {
    pub id: Option<i64>,
    pub name: String,
    pub parent_id: Option<i64>,
}

/// 本地收信规则的条件：所有填写的字段按 AND 组合，留空表示不限制。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RuleConditions {
    pub from: String,
    pub to: String,
    pub subject: String,
    pub keywords: String,
    pub has_attachments: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalRule {
    pub id: i64,
    pub name: String,
    pub enabled: bool,
    pub sort: i64,
    pub conditions: RuleConditions,
    pub folder_ids: Vec<i64>,
    pub active_since: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct LocalRuleInput {
    pub id: Option<i64>,
    pub name: String,
    pub enabled: bool,
    pub conditions: RuleConditions,
    pub folder_ids: Vec<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleCount {
    pub rule_id: i64,
    pub name: String,
    pub matched: i64,
    pub added: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RuleApplyReport {
    pub matched: i64,
    pub added: i64,
    pub rules: Vec<RuleCount>,
}

/// 列表/搜索的筛选条件。
#[derive(Debug, Clone, Default, Deserialize)]
pub struct MsgFilter {
    /// None 或 "all" 表示全部账号
    #[serde(default)]
    pub account_id: Option<String>,
    /// 指定文件夹
    #[serde(default)]
    pub folder_id: Option<i64>,
    /// 只看归进某个本地虚拟文件夹的邮件
    #[serde(default)]
    pub local_folder_id: Option<i64>,
    /// 按角色跨账号聚合，例如"全部收件箱"
    #[serde(default)]
    pub role: Option<FolderRole>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub unread_only: bool,
    #[serde(default)]
    pub starred_only: bool,
    #[serde(default)]
    pub attachments_only: bool,
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub offset: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncReport {
    pub account_id: String,
    pub ok: bool,
    pub new_messages: u32,
    pub elapsed_ms: u64,
    pub error: Option<String>,
}

/// 测试账号连接的结果，分 IMAP/SMTP 两项显示。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountTestResult {
    pub imap: Option<String>,
    pub smtp: Option<String>,
    pub provider: String,
    pub hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DayStat {
    /// YYYY-MM-DD
    pub date: String,
    pub received: i64,
    pub sent: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SenderStat {
    pub name: String,
    pub email: String,
    pub count: i64,
    pub unread: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatsReport {
    pub days: u32,
    pub from: i64,
    pub to: i64,
    pub received: i64,
    pub sent: i64,
    pub unread: i64,
    pub unread_inbox: i64,
    pub with_attachments: i64,
    pub attachment_count: i64,
    pub per_day: Vec<DayStat>,
    pub top_senders: Vec<SenderStat>,
    /// 0..24 各小时收到多少
    pub by_hour: Vec<i64>,
    /// 周一..周日
    pub by_weekday: Vec<i64>,
}

/// 云端快照里的一棵本地文件夹（按 sync_id 跨设备对上，父子关系也按 sync_id 指向）。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SyncLocalFolder {
    pub sync_id: String,
    pub name: String,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
}

/// 云端快照里的一条本地收信规则；folder_ids 存文件夹 sync_id。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SyncRule {
    pub sync_id: String,
    pub name: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub sort: i64,
    #[serde(default)]
    pub conditions: RuleConditions,
    #[serde(default)]
    pub folder_ids: Vec<String>,
    #[serde(default)]
    pub active_since: i64,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
}

/// 一封邮件属于某个本地文件夹的归类关系；只同步带 Message-ID 的邮件。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SyncLocalLink {
    pub account_email: String,
    pub message_id: String,
    pub folder_id: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub added_at: i64,
}

/// 删除墓碑：让删除也能跨设备传播，并压住旧快照里带回来的数据。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncTombstone {
    pub entity: String,
    pub sync_id: String,
    pub deleted_at: i64,
}

/// 云端账号绑定信息（只有用户名/服务器/用户 id，不含令牌和密码）。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OnlineBinding {
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub server: String,
    #[serde(default)]
    pub user_id: String,
    #[serde(default)]
    pub registered_at: i64,
}

/// 推送给界面的事件。Tauri 原样转发给前端。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    AccountStatus {
        account_id: String,
        status: AccountStatus,
    },
    /// 文件夹列表或未读数变化
    FoldersChanged {
        account_id: String,
    },
    /// 文件夹内容变化（新邮件、标记、删除），前端按需刷新列表
    MessagesChanged {
        account_id: String,
        folder_id: i64,
    },
    /// 新到的邮件，用于通知/角标
    NewMessages {
        account_id: String,
        messages: Vec<MessageSummary>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_users_fall_back_to_email() {
        let a = Account {
            id: "1".into(),
            email: "a@b.com".into(),
            display_name: String::new(),
            label: String::new(),
            provider: "qq".into(),
            imap: ServerConf::default(),
            smtp: ServerConf {
                username: "x".into(),
                ..Default::default()
            },
            tls_mode: TlsMode::Strict,
            is_default: true,
            enabled: true,
            poll_interval_secs: 60,
            idle_enabled: true,
            initial_sync_days: 90,
            sort: 0,
            created_at: 0,
        };
        assert_eq!(a.imap_user(), "a@b.com");
        assert_eq!(a.smtp_user(), "x");
    }

    #[test]
    fn enums_serialize_snake_case() {
        assert_eq!(serde_json::to_value(Security::StartTls).unwrap(), "starttls");
        assert_eq!(serde_json::to_value(FolderRole::Junk).unwrap(), "junk");
        assert_eq!(FolderRole::parse("sent"), FolderRole::Sent);
    }
}
