# 在 WorkBuddy 里接入 MailHub MCP

把 MailHub 的本地 MCP 服务（`mailhub-mcp.exe`）接到 WorkBuddy，让 AI 助手直接列邮件、搜邮件、读信、发信、管联系人和邮件组。

2026-12-27 在 WorkBuddy 5.13.2（Windows）上实际跑通（当天首验 0.4.1，晚 23:23 用 0.5.6 复测仍通），记录如下。

> 在线版文档可能有缓存：以重新请求的 <https://mailhub-backup.meta-qa.cn/docs> 与 <https://mailhub-backup.meta-qa.cn/downloads/latest.json> 为准。

## 先说结论

- WorkBuddy 走**用户级 `mcp.json`**，stdin/stdout 启本地进程，不经过任何远程地址。
- `https://mailhub-backup.meta-qa.cn/docs` 只是**给 AI 看的说明页**，不是 MCP 端点，不要往 WorkBuddy 里填这个 URL。
- 配置写完**必须重启 WorkBuddy**（托盘退出再打开）才会出现；面板里的 "+ 添加 MCP" 不是必需步骤。
- 接入后工具名带前缀：`mcp__mailhub__mail_accounts`、`mcp__mailhub__mail_list` 这样。

## 接入步骤

### 1. 确认本机已装 MailHub

`mailhub-mcp.exe` 一般在：

```
C:\Users\<用户名>\AppData\Local\MailHub\bin\mailhub-mcp.exe
```

MailHub 本体没开也能用：第一次调用工具时 `mailhub-mcp.exe` 会自己把 MailHub 拉起来（后台运行、不弹窗）。邮箱账号要提前在 MailHub 里加好（设置 → 邮箱账号 → 右上角「添加邮箱」，邮箱 + 授权码）。

### 2. 写配置

文件：`C:\Users\<用户名>\.workbuddy\mcp.json`（即 `~/.workbuddy/mcp.json`）。没有就新建，已有内容只加 `mailhub` 这一段，不要整文件覆盖：

```json
{
  "mcpServers": {
    "mailhub": {
      "command": "C:\\Users\\<用户名>\\AppData\\Local\\MailHub\\bin\\mailhub-mcp.exe"
    }
  }
}
```

注意 JSON 里反斜杠要双写。路径里带空格（如 `X16 PLUS`）不用加引号，JSON 字符串本身已经包住。

### 3. 重启 WorkBuddy，在面板里信任

1. 托盘右键**完全退出** WorkBuddy，再重新打开。
2. 打开 MCP 服务管理（连接器相关入口），"我的 MCP" 里应该多出 `mailhub`。
3. 点信任 / 连接。首次信任是必须的：WorkBuddy 不会静默运行没被信任的本地程序。

### 4. 新建会话验证

旧会话不会加载新工具，必须新建一个会话。然后让它执行：

```
列出我的邮箱账号和未读数
```

能返回账号、文件夹、未读数就说明通了。工具列表里出现 `mail_*` 系列即成功。

## 一键接入程序（0.5.5+，可选）

MailHub 从 0.5.5 起自带 `bin\mailhub-onboard.exe`，能直接写 WorkBuddy 的 `~/.workbuddy/mcp.json` 并安装 Skill，省掉手写配置。要求 WorkBuddy 已安装并至少启动/登录过一次；写入前先 `--dry-run` 看要改什么，确认后再 `--confirm`：

```powershell
$onboard = "$env:LOCALAPPDATA\MailHub\bin\mailhub-onboard.exe"
& $onboard check
& $onboard agents
& $onboard install-and-configure workbuddy --dry-run
& $onboard install-and-configure workbuddy --confirm
& $onboard verify workbuddy --live
```

`verify --live` 只验证配置和 MCP 协议层，不代表当前会话已加载工具；之后仍要完成「托盘退出重启 → 面板点信任 → 新建会话」这三步（同上面的步骤 3、4）。

**注意**：WorkBuddy 的 `mcp.json` 默认可能是空数组 `[]`，不是 `{}`，手改时要换成对象；一键接入程序会处理这个问题。卸载/移除用 `remove workbuddy --dry-run` → `remove workbuddy --confirm`。

## 排查：面板里看不到 mailhub

2026-12-27 实际踩到一次：`mcp.json` 写对了、`mailhub-mcp.exe` 也能跑，但面板"我的 MCP"里只有插件自带的 `computer-use`。

**根因**：WorkBuddy 的 MCP 列表在**启动时读一次** `mcp.json`，之后不监听文件变化。当时客户端自 12-25 起一直没退出，列表是启动时的缓存。日志里能直接看到区别：

- 没读到时：`wb:mcp:list` 返回的是缓存，守护进程日志里没有任何 `mailhub` 字样。
- 读到并连上后：守护进程日志出现 `[MCP-AuthDiag] stdio-connected {"id":"custom-mcp:mailhub",...}`。

**解决**：完全退出重开。不要靠反复改文件或反复点面板刷新。

## 配置字段说明

用户级 `mcp.json` 的 stdio 条目常用字段：

| 字段 | 必填 | 说明 |
|---|---|---|
| `command` | 是 | 可执行文件路径 |
| `args` | 否 | 启动参数数组 |
| `env` | 否 | 传给子进程的环境变量 |
| `cwd` | 否 | 工作目录，不填用工作区根目录 |
| `type` | 否 | 本地进程可省略，靠 `command` 推断为 stdio |
| `disabled` | 否 | `true` 为停用 |

`${VAR}` 占位符只在连接器包自带的 `mcp.json` 里由平台替换；用户自己写的 `~/.workbuddy/mcp.json` 不会展开，值要写实。

## 不走界面时的冒烟测试

想单独确认 `mailhub-mcp.exe` 没问题，可以直接喂 JSON-RPC 给它（探测用的临时文件测完删掉）：

```bash
printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"probe","version":"1.0"}}}' \
  '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}' \
| "/c/Users/<用户名>/AppData/Local/MailHub/bin/mailhub-mcp.exe"
```

2026-12-27 实测返回：协议版本 `2025-06-18`，服务端 `mailhub-mcp 0.5.6`（晚 23:23 复测；当天早些时候 0.4.1 也返回同一份 13 个工具），工具名未变，与 `docs/MCP.md` 的清单一致。

首次调用会尝试在后台拉起 MailHub 主程序并等它就绪，通常几秒，冷启动最多约 60 秒；等不到会提示「请重试」，重试一次即可。首次调用需要本机端口 `41965` 可用。

再调一次只读的 `mail_accounts` 可以验证到主程序的链路（会顺带把 MailHub 拉起来）：

```json
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"mail_accounts","arguments":{}}}
```

## 接入后的工具清单（13 个）

模型侧名字统一加 `mcp__mailhub__` 前缀，下表写的是不带前缀的工具本名：

| 工具 | 用途 |
|---|---|
| `mail_accounts` | 列出账号、连接状态、未读数和文件夹（拿 `account_id` / `folder_id`） |
| `mail_account_add` | 添加/更新邮箱账号（邮箱 + 授权码） |
| `mail_list` | 按文件夹列邮件，最新在前 |
| `mail_search` | 全文搜索，支持 `from:` `to:` `after:` 等写法 |
| `mail_read` | 读一封邮件正文和附件列表，不会标成已读 |
| `mail_manage` | 标已读/未读、星标、移动、删除、下载完整正文 |
| `mail_send` | 发邮件，支持 to/cc/bcc、附件、回复串会话 |
| `mail_contacts` | 联系人增删改查、打标签、导入导出 |
| `mail_groups` | 邮件组（群发收件人集合）新建/更新/删除/列出 |
| `mail_stats` | 收发统计、活跃时段、来往最多的人 |
| `mail_sync` | 立即同步、查看同步状态 |
| `mail_save_attachment` | 把附件存成本地文件 |
| `mail_backup` | 云端备份账号：注册/登录/上传/恢复 |

参数速查和常用工作流见同目录的 `docs/MCP.md`。

## 安全边界

- MCP 只在 `127.0.0.1` 上和 MailHub 通信，令牌每次启动随机生成，邮件数据不出本机。
- 邮箱授权码存在 Windows 凭据管理器里，工具的返回和日志都不带授权码；也不要让用户在对话里发授权码。
- `mail_send` 会真实发信，`mail_manage` 的 `delete_forever` 不可恢复。让助手执行这两类操作前先确认收件人和内容。
- `runtime.json` 里的端口和令牌不要外传，不要写进日志或对话。

## 版本环境

| 项 | 值 |
|---|---|
| 日期 | 2026-12-27（23:23 用 0.5.6 复测） |
| WorkBuddy | 5.13.2（Windows） |
| 用户级 MCP 配置 | `C:\Users\<用户名>\.workbuddy\mcp.json` |
| MailHub MCP 服务 | `mailhub-mcp.exe` 0.5.6（首次验证 0.4.1） |
| MCP 协议版本 | 2025-06-18 |
| 传输方式 | 本地 stdio |
| 工具数 | 13 |
