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
    /// list 列出（可按 search 过滤） | get 按 id 查 | add 新增（同名邮箱已存在则更新） | update 按 id 修改 | delete 按 id 删除 | promote 把自动收集的联系人转为正式联系人 | enable/disable 停用或启用（停用后写信联想不再带出） | counts 数量 | import 从外部通讯录文件导入 | export 把本地通讯录合并进外部文件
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
    /// import：直接给联系人列表 [{name, email, note}]，不从文件读
    #[serde(default)]
    pub contacts: Option<Vec<serde_json::Value>>,
    /// enable / disable：true 启用、false 停用；enable 时不填默认 true，disable 时默认 false
    #[serde(default)]
    pub enabled: Option<bool>,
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
pub struct BackupArgs {
    /// 操作：status 看状态、register 开启在线备份、bind 换电脑绑定已有备份、upload 立即上传、restore 把服务器上的备份恢复到本机、change_password 改备份密码、unlink 解绑、key 查看恢复密钥
    pub action: String,
    /// register/bind：备份密码（至少 6 位，加密备份内容用，服务器不知道它）
    #[serde(default)]
    pub password: Option<String>,
    /// register：邀请码（服务器开启邀请制时）
    #[serde(default)]
    pub invite: Option<String>,
    /// bind：服务器上的备份 ID（12 位）
    #[serde(default)]
    pub account_id: Option<String>,
    /// bind：恢复密钥（43 位，之前开启时保存下来的）
    #[serde(default)]
    pub recovery_key: Option<String>,
    /// change_password：新备份密码
    #[serde(default)]
    pub new_password: Option<String>,
    /// unlink：是否同时清空服务器上的备份数据（默认 false，只解绑本机）
    #[serde(default)]
    pub wipe_server: Option<bool>,
    /// status：是否探测服务器在线，默认 true
    #[serde(default)]
    pub ping: Option<bool>,
}

