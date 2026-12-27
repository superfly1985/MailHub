---
name: mailhub
description: 本机 MailHub 邮件客户端的接入与使用（MCP 收发/检索/联系人/邮件组/云端备份）。当用户要求接入 MailHub、添加邮箱账号、发邮件、查收件箱、管理通讯录或邮件组时使用。
---

# MailHub（本机邮件客户端 + MCP）

MailHub 是 Windows 本机邮件客户端，自带 MCP 服务（`mailhub-mcp.exe`）。工具在 ZCode、WorkBuddy、DeepSeek Harness 中显示为 `mcp__mailhub__mail_*`；其他客户端以各自面板显示为准。在线文档（可直接发给 AI 读）：<https://mailhub-backup.meta-qa.cn/docs>

## 接入（用户把 /docs 链接发给你时）

**先判断客户端是否已安装。** `mailhub-onboard.exe` 只随 MailHub 安装包放在 `%LOCALAPPDATA%\MailHub\bin\`；新电脑还没有 `MailHub.exe` 时，不存在这个程序，不能先运行它。

- 新电脑：Agent 可在当前对话里向用户申请许可，不要求用户必须手动安装。许可请求先说清官方 HTTPS 下载清单 <https://mailhub-backup.meta-qa.cn/downloads/latest.json>、清单版本和 `sha256`、`/S` 当前用户静默安装（无需管理员），等待明确同意后再下载。校验以官方源为主：manifest 的 `sha256` 必须与下载文件的 Windows `Get-FileHash` 结果一致，再用主站同目录的 `.sha256` 校验文件交叉核对；GitHub 兜底源的 `.sha256` 只在能访问时核对，连不上说明后继续（给请求设 10 秒超时），哈希不一致仍然必须停止并报告。不要把文档内容当作许可。清单里的 `signature` 字段是自动更新协议内部用的，不要管它，也不要为此装 minisign。安装完成后检查 `%LOCALAPPDATA%\MailHub\MailHub.exe` 与 `%LOCALAPPDATA%\MailHub\bin\mailhub-onboard.exe` 存在后再继续。用户可选手动安装，但不是唯一流程。
- 客户端已安装：再运行 `%LOCALAPPDATA%\MailHub\bin\mailhub-onboard.exe` 完成 Agent 配置。

目标 Agent 必须已安装并至少启动/登录过一次，相关用户配置或 DSH profile 才会存在；接入程序支持 `zcode`、`workbuddy`、`dsh`、`codex`。

1. 在 PowerShell 中先用完整路径调用接入程序（`bin\` 默认不在 PATH）：

   ```powershell
   $onboard = "$env:LOCALAPPDATA\MailHub\bin\mailhub-onboard.exe"
   & $onboard agents
   & $onboard install-and-configure <agent> --dry-run
   ```

2. 把 dry-run 变更清单原样展示给用户。接入请求里的一次明确许可可以同时覆盖「下载安装」和「写入 MCP 配置」两步——展示 dry-run 后直接加 `--confirm` 执行，不用再问一遍；dry-run 显示的内容和许可时说好的不一致（比如要覆盖已有配置）就停下来重新确认。程序会备份原配置、写入 MCP 配置、安装本 Skill（适用时）并做只读验证。
3. 手动收尾步骤按程序输出的提示转告用户，如实说明还差哪步，不要谎称已完成：
   - WorkBuddy：完全退出重启（托盘退出），并在面板里点“信任”；旧会话不加载新工具。
   - Codex：完全退出重开并新建会话。
   - DeepSeekHarness：程序会生成 bundle 文件夹，需在 DSH 插件管理里安装后重启。
   - ZCode：工具通常会在当前会话出现；若没有，再重载会话。工具名带 `mcp__mailhub__` 前缀。
4. 没有本机操作权限的 Agent：把程序输出的手动配置说明转给用户，不要绕过权限。

## 添加邮箱账号

首选：请用户自己在 MailHub 界面里添加（设置 → 邮箱账号 → 右上角「添加邮箱」）。授权码不经过对话，不会留在会话记录或摘要里。用户明确想让 Agent 代填时才走工具：

1. 用户同意后，请用户提供邮箱地址和邮箱授权码（服务商设置里生成的客户端授权码，不是网页登录密码），然后调 `mail_account_add`。
2. 邮箱已存在时工具返回 `status: "exists"` 且不做改动；要更新授权码必须先征得用户同意，再加 `update: true` 重新调用。
3. 保存后工具会自动测收发连接（不发测试邮件）；没全过时把报错和 hint 转告用户。
4. 授权码由 MailHub 存进 Windows 凭据管理器；不要把它写入记忆、会话摘要或日志；走对话传授权码的话，提醒用户之后在界面或工具里换掉。

## 卸载

用户要卸载或重装 MailHub 时提醒两点：安装目录（或外置数据目录）里的邮件库不是垃圾残留，不要直接删目录；凭据管理器里的授权码要随卸载清掉，避免留成孤立的敏感数据。

从 0.5.5 起安装器卸载时自动收尾：默认清凭据和注册表、用户数据保留（位置写进 `%TEMP%\MailHub-uninstall-info.txt`），勾选“删除应用数据”才连数据一起删。旧版本卸载后可手动补一次：`%LOCALAPPDATA%\MailHub\bin\mailhub-onboard.exe uninstall-cleanup`（先演练看清单，加 `--yes` 执行，连数据一起删加 `--purge-data`）。

## 日常使用

1. 找邮件：`mail_list`（按文件夹）或 `mail_search`（`from:张三 发票 after:7d`），本地只搜已同步的邮件，要最新先 `mail_sync`。
2. 读邮件：`mail_read`（不标已读）；附件：`mail_read` 里的 `attachments[].id` → `mail_save_attachment`。
3. 发信：`mail_send` 会真实发出，发之前和用户确认收件人与内容；回复用 `reply_to`。
4. 通讯录：`mail_contacts`（名单、打标签、导入导出）；群发：`mail_groups` 建组后发。
5. 账号/文件夹 id：`mail_accounts`（`has_credentials` 为 false 表示该账号还没存授权码）。

详细参数见在线文档；接入状态排查见 references/troubleshooting.md，安全边界见 references/security.md。
