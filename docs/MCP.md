# MailHub MCP 使用说明

MailHub 是 Windows 本机邮件客户端。它自带一个 MCP 服务（`mailhub-mcp`），AI 助手接入后可以：列邮件、搜邮件、读信、发信、标记/移动/删除、添加/更新邮箱账号、管理联系人和邮件组、看统计、立即同步、管理云端备份。

**数据边界**：MCP 只连本机回环地址（127.0.0.1）上的 MailHub，邮件数据不出这台电脑。邮箱授权码由 MailHub 存进 Windows 凭据管理器，工具的返回和日志都不带授权码。发送、标记、删除等操作会同步到邮箱服务器，其余操作都只动本地数据库。

在线版文档（给 AI 助手直接引用）：<https://mailhub-backup.meta-qa.cn/docs>

## 安装与从零接入

**先判断：新电脑还没有 MailHub 时，不能运行 `mailhub-onboard.exe`——它只随 MailHub 安装包安装到本机。**

- **Agent 安装**：先向用户说明要从 MailHub 官方源下载并安装，再等用户明确同意；然后打开 <https://mailhub-backup.meta-qa.cn/downloads/latest.json>，取 `platforms["windows-x86_64"].url` 对应的安装包，按当前用户静默安装（`/S`，无需管理员）。等待安装进程结束，并确认 `%LOCALAPPDATA%\MailHub\MailHub.exe` 和 `%LOCALAPPDATA%\MailHub\bin\mailhub-onboard.exe` 都存在，再继续接入。若未获同意或不能下载/执行，就把 <https://mailhub-backup.meta-qa.cn/downloads/> 官方下载页交给用户手动安装。
- **手动安装**：从 <https://mailhub-backup.meta-qa.cn/downloads/> 下载并运行安装包。
- **客户端已安装**：才运行 `%LOCALAPPDATA%\MailHub\bin\mailhub-onboard.exe`；先 `install-and-configure <agent> --dry-run` 展示变更，用户确认后再加 `--confirm` 写入。

安装后可以让 Agent 通过 `mail_account_add` 添加邮箱；授权码由 MailHub 存进 Windows 凭据管理器。

若不使用 `mailhub-onboard`，也可以手动接入 MCP：把下面配置加到 AI 助手设置里（MailHub 中也可在 设置 → MCP 接入 直接复制）：

```json
{
  "mcpServers": {
    "mailhub": { "command": "C:\\Users\\<用户名>\\AppData\\Local\\MailHub\\bin\\mailhub-mcp.exe" }
  }
}
```

重启 AI 助手，工具列表里出现 `mail_*` 开头的工具即成功。

**说明**：

- MailHub 没开也没关系，助手第一次调用工具时 `mailhub-mcp` 会自动把它拉起来（后台运行，不弹窗）。最小化到托盘即可。
- 账号可以让助手用 `mail_account_add` 直接添加（用户提供邮箱和授权码），也可以在 MailHub 里添加（设置 → 账号，填邮箱 + 授权码）。
- 本地只搜得到已同步下来的邮件。要最新邮件先调 `mail_sync`。
- `mailhub-mcp` 读取 MailHub 数据目录下 `runtime.json` 里的端口和令牌来回环地址通信，这个令牌是每次启动随机生成的，不要外传。

## 工具总览（13 个）

| 工具 | 用途 |
|---|---|
| `mail_accounts` | 列出邮箱账号、连接状态、是否已存授权码、未读数、文件夹（拿 account_id / folder_id） |
| `mail_account_add` | 添加/更新邮箱账号（邮箱 + 授权码），保存后测收发连接 |
| `mail_list` | 按文件夹列邮件，最新在前 |
| `mail_search` | 全文搜索，支持 from: to: after: 等写法 |
| `mail_read` | 读一封邮件的正文和附件列表（不会标成已读） |
| `mail_manage` | 标已读/未读、星标、移动、删除、下载完整正文 |
| `mail_send` | 发邮件，支持 to/cc/bcc、附件、回复串会话 |
| `mail_contacts` | 联系人增删改查、批量打标签、导入导出 |
| `mail_groups` | 邮件组（群发收件人集合）的新建/更新/删除/列出 |
| `mail_stats` | 收发统计、活跃时段、来往最多的人 |
| `mail_sync` | 立即同步、查看同步状态 |
| `mail_save_attachment` | 把附件存成本地文件 |
| `mail_backup` | 云端备份账号：注册/登录/上传/恢复 |

不指定 `account_id` 时都用默认账号。

## 常用工作流

**找邮件并读**：

```
mail_sync {}
mail_search { "query": "from:张三 发票 after:7d" }
mail_read   { "id": 123 }
```

**回复**（自动带 In-Reply-To/References，客户端能串成会话）：

```
mail_send { "reply_to": 123, "text": "收到了，明天给你。" }
```

**发新邮件**：

```
mail_send { "to": ["李四 <lisi@x.com>"], "cc": ["wang@x.com"],
            "subject": "合同", "text": "见附件。",
            "attachments": ["D:/docs/合同.pdf"] }
```

**群发**：先用 `mail_groups` 建组，再按组发（群发时把收件人放进密送可以互不见地址）：

```
mail_groups { "action": "save", "name": "客户",
              "members": [{ "email": "a@x.com", "name": "阿一" }] }
mail_groups { "action": "list" }
mail_send   { "bcc": ["a@x.com", "b@x.com"], "subject": "通知", "text": "..." }
```

**联系人分类**（标签建议用预置：同事/客户/供应商/家人/朋友/订阅）：

```
mail_contacts { "action": "tag",
                "contacts": [{ "email": "a@x.com", "tag": "客户" }] }
```

## 工具参数速查

### mail_accounts

无参数。返回每个账号的 `id`、邮箱、连接状态、`has_credentials`（是否已保存授权码）、未读数和文件夹列表（文件夹含 `id` 和显示名）。其它工具要用的 `account_id`、`folder_id` 都从这里拿。`has_credentials` 为 false 多半是云端恢复过但本机还没填授权码，用 `mail_account_add` 补上即可。

### mail_account_add

添加或更新邮箱账号。授权码由 MailHub 存进 Windows 凭据管理器；返回不含授权码。

| 参数 | 说明 |
|---|---|
| `email` | 邮箱地址（必填） |
| `auth_code` | 邮箱授权码（必填；服务商设置里生成的客户端授权码，不是网页登录密码） |
| `smtp_auth_code` | SMTP 授权码，仅收发授权码不同时填 |
| `display_name` / `label` | 发件显示名 / 侧栏短名字，不填自动取邮箱前缀 |
| `provider` | 服务商 id（163、qq、sina、139、custom 等）；不填按邮箱自动识别 |
| `imap_host` / `imap_port` | 自定义 IMAP 服务器，端口默认 993（143 按 STARTTLS） |
| `smtp_host` / `smtp_port` | 自定义 SMTP 服务器，端口默认 465（587 按 STARTTLS） |
| `tls_mode` | strict（默认）/ compat（放宽主机名校验，网易节点池）/ insecure（仅自签服务器） |
| `test` | 保存后是否测试收发连接，默认 true；测试不发送邮件 |
| `update` | 邮箱已存在时是否更新授权码；必须先征得用户同意才能传 true |

邮箱已存在时不做任何改动，返回 `status: "exists"` 和现有账号信息，助手应先问用户是否更新授权码。保存成功但连接测试没全过时，账号会保留，返回里带 `test.imap_error` / `test.smtp_error` 和 `hint`。

### mail_list

| 参数 | 说明 |
|---|---|
| `role` | inbox 收件箱（默认）/ sent / drafts / trash / junk / archive / all |
| `account_id` | 只看这个账号 |
| `folder_id` | 指定文件夹（和 role 二选一） |
| `unread_only` / `starred_only` / `attachments_only` | 过滤开关 |
| `limit` / `offset` | 翻页，默认 20，最多 100 |

### mail_search

`query` 支持的写法：`from:` `to:` `subject:` `is:unread` `is:read` `is:starred` `has:attachment` `after:3d`（最近 3 天，也支持 `after:2026-01-01`）`before:` `account:` `folder:`；其余文字全文匹配，中文按字命中，不用分词。例：`from:张三 发票 after:7d`。

### mail_read

| 参数 | 说明 |
|---|---|
| `id` | 邮件 id（必填） |
| `max_chars` | 正文最多返回多少字符，默认 20000 |
| `include_html` | 是否返回 HTML 原文，默认 false |

返回主题、发件人、时间、正文和 `attachments[]`（每个附件有 `id`、文件名、大小）。

### mail_manage

| 参数 | 说明 |
|---|---|
| `action` | `mark_read` `mark_unread` `star` `unstar` `delete`（移到已删除） `delete_forever`（彻底删，不可恢复） `move` `fetch_full`（下载完整正文和附件） |
| `ids` | 邮件 id 列表；move 时必须属于同一个账号 |
| `to_folder_id` / `to` | move 的目标，二选一（`to` 可以填角色名或文件夹显示名） |

### mail_send

| 参数 | 说明 |
|---|---|
| `to` / `cc` / `bcc` | 收件人列表，每项 `a@b.com` 或 `张三 <a@b.com>`；回复时可省略 to |
| `subject` | 回复时不填 = 自动 "Re: 原主题" |
| `text` / `html` | 只给 text 会自动生成对应 HTML；两个都给则互为备选 |
| `attachments` | 附件本地路径列表 |
| `account_id` | 用哪个账号发，不填 = 默认账号 |
| `reply_to` | 回复哪封（邮件 id） |

### mail_contacts

`action`：`list`（可按 `search` 关键字、`source` 过滤）| `get` | `add`（同邮箱已存在则更新）| `update` | `delete` | `tag`（`contacts` 传 `[{email, tag}]` 批量打标签，空串清除）| `promote`（自动收集转正式）| `enable` / `disable`（停用后写信联想不再带出）| `counts` | `import` / `export`（外部 JSON 通讯录文件）。

### mail_groups

`action`：`list`（含成员，群发前用它拿收件人名单）| `save`（传 `id` 更新、不传新建；组名全局唯一，成员 `[{email, name}]`，非法/重复邮箱自动丢弃）| `delete`。

邮件组随云端备份在多台电脑间同步：同名组合并成员（并集），删除不跨设备传播。

### mail_stats

`days`（默认 30）+ `account_id`。返回收发件数量、活跃时段、来往最多的人等。

### mail_sync

`account_id` 可选。触发一次立即同步并返回各账号同步状态。

### mail_save_attachment

`attachment_id`（来自 `mail_read` 的 `attachments[].id`）+ `path`（目录用原文件名，或完整文件路径；不填存到 MailHub 附件目录）。返回保存后的文件路径。

### mail_backup

`action`：`status`（登录和同步状态）| `register`（注册云端账号并开始备份）| `login`（换电脑后在本机登录已有账号）| `logout` | `upload`（立即上传）| `restore`（把服务器备份恢复到本机）| `change_password` | `unlink`（删除云端账号）。

备份是零知识的：服务器只存密文，密码不出本机。恢复时本机已有的数据按邮箱对账号合并、通讯录取并集，不会覆盖丢失。

## 按 Agent 接入（四家均已真机验证，2026-12-27）

接入程序 `mailhub-onboard.exe`（和 mailhub-mcp.exe 同目录，随安装包发布）可以自动完成下面这些配置；这里同时给出手动做法。各家的 `command` 都要按本机实际安装位置生成，不要照抄示例路径。

**第 0 步（新电脑）：先确认客户端装没装。** 接入程序和 MCP 程序都在 MailHub 安装目录的 `bin\` 里（一般是 `C:\Users\<用户名>\AppData\Local\MailHub\bin\`）；找不到 `mailhub-onboard.exe` 就是这台电脑还没装 MailHub，先装客户端（装完不用手动打开，MCP 首次调用会自动拉起）：

- **Agent 自动装（获用户明确同意后）**：先说明会从 MailHub 官方 HTTPS 下载并静默安装当前用户版（无需管理员），等用户明确同意后，再读 <https://mailhub-backup.meta-qa.cn/downloads/latest.json>，取 `platforms["windows-x86_64"].url` 下载并运行 `安装包 /S`。等待安装进程退出，并确认默认目录下 `MailHub.exe` 与 `bin\mailhub-onboard.exe` 都存在后再继续；安装失败就停下报告，不要反复启动安装器。没有同意就停在下载页，让用户自己下载并点安装向导。
- **手动装**：从下载页 <https://mailhub-backup.meta-qa.cn/downloads/> 拿安装包，正常点安装向导。

静默安装需要 Windows 能联网；如果机器没有 WebView2 Runtime，安装器会从 Microsoft 下载运行环境，网络拦截时会失败，改为先安装官方 WebView2 Runtime 或使用普通安装向导。若 MailHub 安装在非默认目录，运行接入程序前将 `MAILHUB_HOME` 指向包含 `MailHub.exe` 的安装目录。

- `bin\` 里有接入程序但客户端没了（部分卸载等）：照常跑 `install-and-configure <agent> --dry-run`；确认后加 `--confirm` 会下载已验签的官方安装包并打开交互安装向导。按向导完成后，重跑同一条命令继续配置（这条程序内路径不是静默安装）。

| Agent | 配置方式 | 生效步骤 |
|---|---|---|
| ZCode | 用户配置 `~/.zcode/cli/config.json` 的 `mcp.servers.mailhub`，值 `{"type": "stdio", "command": "<exe 路径>"}`；接入 Skill 装到 `~/.zcode/skills/mailhub/` | 重启或重载会话 |
| WorkBuddy | 用户级 `~/.workbuddy/mcp.json`：`mcpServers.mailhub = {"command": "<exe 路径>"}`（默认是空数组，要换成对象）；Skill 装到 `~/.workbuddy/skills/mailhub/` | 托盘完全退出重启 → 面板里点“信任” → 新建会话；列表只在启动时读一次 |
| DeepSeekHarness | 接入程序生成“纯配置 bundle”文件夹（cordis.patch.yml 插入官方 `@deepseek-ai/dsh-mcp-client`，stdio，`serverName: mailhub`，`toolCallTimeoutMs: 660000`、`failOnStartupError: true`） | 在 DSH 插件管理里安装该文件夹后重启；工具名前缀 `mcp__mailhub__`；DSH 不读 MCP 只读/破坏性标注，发信删除前的确认靠提示词 |
| Codex | 官方命令 `codex mcp add mailhub -- "<exe 路径>"`（写入 `~/.codex/config.toml`）；已有条目先 `codex mcp get mailhub` 核对 | 完全退出重开 Codex 并新建会话；`codex mcp list` 查状态 |

接入程序用法（先演练再写入）：

```
mailhub-onboard agents
mailhub-onboard install-and-configure <agent> --dry-run   # 把输出给用户确认
mailhub-onboard install-and-configure <agent> --confirm   # 确认后写入，原配置自动备份
mailhub-onboard verify all --live                         # 验证本机已检测到的 Agent（只读，不发邮件）
```

## 安全与隐私

- MCP 与 MailHub 之间只在 `127.0.0.1` 通信，带启动时随机生成的令牌；令牌和授权码都不要写进日志或对话。
- 邮箱授权码只通过 `mail_account_add` 交给 MailHub 存进系统凭据库；工具返回和日志不带授权码，也不要把它写进记忆、会话摘要或日志。
- `mail_send` 会真实发出邮件，AI 助手发信前建议向用户确认收件人和内容。
- `mail_manage` 的 `delete_forever` 不可恢复，删除类操作同样建议先确认。
