---
name: mailhub
description: 本机 MailHub 邮件客户端的接入与使用（MCP 收发/检索/联系人/邮件组/云端备份）。当用户要求接入 MailHub、添加邮箱账号、发邮件、查收件箱、管理通讯录或邮件组时使用。
---

# MailHub（本机邮件客户端 + MCP）

MailHub 是 Windows 本机邮件客户端，自带 MCP 服务（`mailhub-mcp.exe`）。工具以 `mail_` 开头；在 WorkBuddy / DeepSeek Harness 里带 `mcp__mailhub__` 前缀。在线文档（可直接发给 AI 读）：<https://mailhub-backup.meta-qa.cn/docs>

## 接入（用户把 /docs 链接发给你时）

**先判断客户端是否已安装。** `mailhub-onboard.exe` 只随 MailHub 安装包放在 `%LOCALAPPDATA%\MailHub\bin\`；新电脑还没有 `MailHub.exe` 时，不存在这个程序，不能先运行它。

- 新电脑：先说明要下载并安装 MailHub，获得用户明确同意后再打开 <https://mailhub-backup.meta-qa.cn/downloads/latest.json>，取 `platforms["windows-x86_64"].url` 下载官方安装包并用 `/S` 按当前用户静默安装（无需管理员）。等待进程退出，确认 `%LOCALAPPDATA%\MailHub\MailHub.exe` 与 `%LOCALAPPDATA%\MailHub\bin\mailhub-onboard.exe` 存在后再继续。没有同意或无法下载/运行时，只给用户官方下载页 <https://mailhub-backup.meta-qa.cn/downloads/>，不要假装接入程序已运行。
- 客户端已安装：再运行 `%LOCALAPPDATA%\MailHub\bin\mailhub-onboard.exe` 完成 Agent 配置。

1. `mailhub-onboard agents` —— 看四个首发 Agent（ZCode、WorkBuddy、DeepSeekHarness、Codex）在这台电脑上的接入状态。
2. `mailhub-onboard install-and-configure <agent> --dry-run` —— 拿到将要执行的变更清单，原样展示给用户确认。
3. 用户同意后加 `--confirm` 重新运行：程序自动备份原配置、写入 MCP 配置、安装本 Skill，并做只读验证。改动都有备份，可撤销。
4. 手动收尾步骤按程序输出的提示转告用户，如实说明还差哪步，不要谎称已完成：
   - WorkBuddy：完全退出重启（托盘退出），并在面板里点“信任”；旧会话不加载新工具。
   - Codex：完全退出重开并新建会话。
   - DeepSeekHarness：程序会生成 bundle 文件夹，需在 DSH 插件管理里安装后重启。
   - ZCode：重启或重载会话。
5. 没有本机操作权限的 Agent：把程序输出的手动配置说明转给用户，不要绕过权限。

## 添加邮箱账号

用户同意后，请用户提供邮箱地址和邮箱授权码（服务商设置里生成的客户端授权码，不是网页登录密码），然后调 `mail_account_add`：

- 邮箱已存在时工具返回 `status: "exists"` 且不做改动；要更新授权码必须先征得用户同意，再加 `update: true` 重新调用。
- 保存后工具会自动测收发连接（不发测试邮件）；没全过时把报错和 hint 转告用户。
- 授权码由 MailHub 存进 Windows 凭据管理器；不要把它写入记忆、会话摘要或日志。

## 日常使用

1. 找邮件：`mail_list`（按文件夹）或 `mail_search`（`from:张三 发票 after:7d`），本地只搜已同步的邮件，要最新先 `mail_sync`。
2. 读邮件：`mail_read`（不标已读）；附件：`mail_read` 里的 `attachments[].id` → `mail_save_attachment`。
3. 发信：`mail_send` 会真实发出，发之前和用户确认收件人与内容；回复用 `reply_to`。
4. 通讯录：`mail_contacts`（名单、打标签、导入导出）；群发：`mail_groups` 建组后发。
5. 账号/文件夹 id：`mail_accounts`（`has_credentials` 为 false 表示该账号还没存授权码）。

详细参数见在线文档；接入状态排查见 references/troubleshooting.md，安全边界见 references/security.md。
