//! 各工具的参数。字段上的文档就是给 agent 看的参数说明。

use rmcp::schemars::JsonSchema;
use serde::Deserialize;

#[derive(Deserialize, JsonSchema)]
pub struct ListArgs {
    /// 看哪个文件夹：inbox 收件箱（默认）、sent 已发送、drafts 草稿、trash 已删除、junk 垃件、archive 归档、all 全部
    #[serde(default)]
    pub role: Option<String>,
    /// 只看这个账号（id 见 mail_accounts）；不填 = 全部账号
    #[serde(default)]
    pub account_id: Option<String>,
    /// 指定某个文件夹（folder_id 见 mail_accounts）；和 role 二选一
    #[serde(default)]
    pub folder_id: Option<i64>,
    /// 只看未读
    #[serde(default)]
    pub unread_only: Option<bool>,
    /// 只看星标
    #[serde(default)]
    pub starred_only: Option<bool>,
    /// 只看带附件的
    #[serde(default)]
    pub attachments_only: Option<bool>,
    /// 最多返回几封，默认 20，最多 100
    #[serde(default)]
    pub limit: Option<i64>,
    /// 跳过前面几封，翻页用
    #[serde(default)]
    pub offset: Option<i64>,
}

#[derive(Deserialize, JsonSchema)]
pub struct SearchArgs {
    /// 搜索词。支持 from: to: subject: is:unread is:read is:starred has:attachment after:3d before:2026-01-01 account: folder:，其余文字按全文匹配（中文按字命中，不用分词）。例：from:张三 发票 after:7d
    pub query: String,
    /// 只搜这个账号；不填 = 全部账号
    #[serde(default)]
    pub account_id: Option<String>,
    /// 只搜这个角色的文件夹：inbox、sent、drafts、trash、junk、archive；不填 = 全部文件夹
    #[serde(default)]
    pub role: Option<String>,
    /// 只要最近 N 天的邮件
    #[serde(default)]
    pub days: Option<i64>,
    /// 只要未读
    #[serde(default)]
    pub unread_only: Option<bool>,
    /// 只要带附件的
    #[serde(default)]
    pub attachments_only: Option<bool>,
    /// 最多返回几封，默认 20，最多 100
    #[serde(default)]
    pub limit: Option<i64>,
    /// 跳过前面几封，翻页用
    #[serde(default)]
    pub offset: Option<i64>,
}

#[derive(Deserialize, JsonSchema)]
pub struct ReadArgs {
    /// 邮件 id（来自 mail_list / mail_search）
    pub id: i64,
    /// 正文最多返回多少个字符，超出截断；默认 20000
    #[serde(default)]
    pub max_chars: Option<usize>,
    /// 是否同时返回 HTML 原文；默认 false
    #[serde(default)]
    pub with_html: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
pub struct SendArgs {
    /// 收件人，每项写 `a@b.com` 或 `张三 <a@b.com>`。回复时可以不填，默认回给原发件人
    #[serde(default)]
    pub to: Vec<String>,
    /// 抄送
    #[serde(default)]
    pub cc: Vec<String>,
    /// 密送
    #[serde(default)]
    pub bcc: Vec<String>,
    /// 主题。回复时不填 = 自动用 "Re: 原主题"
    #[serde(default)]
    pub subject: String,
    /// 纯文本正文。只给 text 时 MailHub 会自动生成对应的 HTML
    #[serde(default)]
    pub text: Option<String>,
    /// HTML 正文。和 text 同时给时，支持 HTML 的客户端显示它，不支持显示 text
    #[serde(default)]
    pub html: Option<String>,
    /// 附件的本地路径
    #[serde(default)]
    pub attachments: Vec<String>,
    /// 用哪个账号发（id 见 mail_accounts）；不填 = 默认账号
    #[serde(default)]
    pub account_id: Option<String>,
    /// 回复哪封邮件（邮件 id）：自动带上 In-Reply-To / References，让客户端能串成会话
    #[serde(default)]
    pub reply_to: Option<i64>,
}

#[derive(Deserialize, JsonSchema)]
pub struct ManageArgs {
    /// 要做的事：mark_read 标为已读 | mark_unread 标为未读 | star 加星标 | unstar 去掉星标 | delete 移到已删除 | delete_forever 彻底删除（不可恢复） | move 移到指定文件夹 | fetch_full 下载完整正文和附件
    pub action: String,
    /// 邮件 id 列表（来自 mail_list / mail_search）。move 时必须属于同一个账号
    pub ids: Vec<i64>,
    /// move 的目标文件夹 id（见 mail_accounts）
    #[serde(default)]
    pub to_folder_id: Option<i64>,
    /// move 的目标，按角色（inbox、sent、drafts、trash、junk、archive）或文件夹显示名，和 to_folder_id 二选一
    #[serde(default)]
    pub to: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct ContactArgs {
    /// list 列出（可按 search 过滤） | get 按 id 查 | add 新增（同名邮箱已存在则更新） | update 按 id 修改 | delete 按 id 删除 | tag 按邮箱批量打标签（给 contacts 传 [{email, tag}]，标签建议用预置：同事/客户/供应商/家人/朋友/订阅；空串清除） | promote 把自动收集的联系人转为正式联系人 | enable/disable 停用或启用（停用后写信联想不再带出） | counts 数量 | import 从外部通讯录文件导入 | export 把本地通讯录合并进外部文件
    pub action: String,
    /// 联系人 id
    #[serde(default)]
    pub id: Option<i64>,
    /// 邮箱地址
    #[serde(default)]
    pub email: Option<String>,
    /// 姓名
    #[serde(default)]
    pub name: Option<String>,
    /// 备注
    #[serde(default)]
    pub note: Option<String>,
    /// 分组
    #[serde(default)]
    pub group: Option<String>,
    /// list：按名字、邮箱、备注关键字过滤
    #[serde(default)]
    pub search: Option<String>,
    /// list：只看某一来源，manual 手工添加、import 导入、auto 自动收集；不填 = 全部
    #[serde(default)]
    pub source: Option<String>,
    /// list：最多返回几条，默认 100
    #[serde(default)]
    pub limit: Option<usize>,
    /// import / export：外部通讯录文件路径（JSON）；不填 = 用 MailHub 设置里配置的那份
    #[serde(default)]
    pub path: Option<String>,
    /// export：是否带上自动收集的联系人，默认 false
    #[serde(default)]
    pub include_auto: Option<bool>,
    /// import：直接给联系人列表 [{name, email, note}]；tag：给 [{email, tag}] 批量打标签
    #[serde(default)]
    pub contacts: Option<Vec<serde_json::Value>>,
    /// enable / disable：true 启用、false 停用；enable 时不填默认 true，disable 时默认 false
    #[serde(default)]
    pub enabled: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
pub struct GroupArgs {
    /// list 列出全部邮件组（含成员，群发前用它拿收件人名单） | save 新建或更新（传 id 更新、不传新建；组名全局唯一） | delete 按 id 删除
    pub action: String,
    /// 邮件组 id（save 更新时、delete 时用）
    #[serde(default)]
    pub id: Option<String>,
    /// 组名
    #[serde(default)]
    pub name: Option<String>,
    /// save：成员列表 [{email, name}]，name 可省略；email 非法或重复的会被丢弃
    #[serde(default)]
    pub members: Option<Vec<serde_json::Value>>,
}

#[derive(Deserialize, JsonSchema)]
pub struct StatsArgs {
    /// 统计最近多少天，默认 30
    #[serde(default)]
    pub days: Option<u32>,
    /// 只统计这个账号；不填 = 全部账号
    #[serde(default)]
    pub account_id: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct SyncArgs {
    /// 只同步这个账号；不填 = 全部账号
    #[serde(default)]
    pub account_id: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct SaveAttachmentArgs {
    /// 附件 id（mail_read 结果里 attachments[].id）
    pub attachment_id: i64,
    /// 存到哪里：目录（用原文件名）或完整文件路径；不填 = 存到 MailHub 的附件目录
    #[serde(default)]
    pub path: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct AccountAddArgs {
    /// 邮箱地址
    pub email: String,
    /// 邮箱授权码（在邮箱服务商设置里生成的客户端授权码，不是网页登录密码）
    pub auth_code: String,
    /// SMTP 授权码：只有收发使用不同授权码时才填（多数服务商不用）
    #[serde(default)]
    pub smtp_auth_code: Option<String>,
    /// 发件时的显示名；不填用邮箱 @ 前的部分
    #[serde(default)]
    pub display_name: Option<String>,
    /// 账号在侧栏显示的短名字；不填自动取邮箱前缀
    #[serde(default)]
    pub label: Option<String>,
    /// 服务商 id（163、qq、sina、139、custom 等）；不填按邮箱地址自动识别
    #[serde(default)]
    pub provider: Option<String>,
    /// 自定义 IMAP 服务器地址（服务商改了服务器或用自建服务器时才填）
    #[serde(default)]
    pub imap_host: Option<String>,
    /// 自定义 IMAP 端口，默认 993；143 会按 STARTTLS 处理
    #[serde(default)]
    pub imap_port: Option<u16>,
    /// 自定义 SMTP 服务器地址
    #[serde(default)]
    pub smtp_host: Option<String>,
    /// 自定义 SMTP 端口，默认 465；587 会按 STARTTLS 处理
    #[serde(default)]
    pub smtp_port: Option<u16>,
    /// 证书校验：strict 严格（默认）| compat 放宽主机名校验（网易节点池这类）| insecure 不校验（仅公司自签服务器）
    #[serde(default)]
    pub tls_mode: Option<String>,
    /// 保存后是否测试收发连接，默认 true；测试不会发送邮件
    #[serde(default)]
    pub test: Option<bool>,
    /// 邮箱已存在时是否更新它的授权码；必须先征得用户同意才能传 true
    #[serde(default)]
    pub update: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
pub struct BackupArgs {
    /// 操作：status 看登录和同步状态、register 注册云端账号并开始备份、login 在本机登录已有账号（换电脑）、logout 退出登录、upload 立即上传、restore 把服务器上的备份恢复到本机、change_password 改密码、unlink 删除云端账号
    pub action: String,
    /// register/login：云端账号用户名（2-32 位，字母数字和 . _ - @）
    #[serde(default)]
    pub username: Option<String>,
    /// register/login：密码（至少 6 位，加密备份内容用，服务器不知道它）
    #[serde(default)]
    pub password: Option<String>,
    /// register：邀请码（服务器开启邀请制时）
    #[serde(default)]
    pub invite: Option<String>,
    /// change_password：新密码
    #[serde(default)]
    pub new_password: Option<String>,
    /// unlink：是否连服务器上的账号和数据一起删（默认 false，只退出本机）；true 必须同时给 password
    #[serde(default)]
    pub delete_cloud: Option<bool>,
    /// status：是否探测服务器在线，默认 true
    #[serde(default)]
    pub ping: Option<bool>,
}

