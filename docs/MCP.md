# MailHub MCP 使用说明

MailHub 是 Windows 本机邮件客户端。它自带一个 MCP 服务（`mailhub-mcp`），AI 助手接入后可以：列邮件、搜邮件、读信、发信、标记/移动/删除、添加/更新邮箱账号、管理联系人和邮件组、看统计、立即同步、管理云端备份。

**数据边界**：MCP 与 MailHub 通过本机回环地址（127.0.0.1）通信。邮件正文和附件不会上传到 MailHub 备份服务器；邮箱同步、从邮箱取完整正文/附件时会连接邮箱服务器，云端备份会连接 MailHub 备份服务器，保存附件会写入本地文件。邮箱授权码由 MailHub 存进 Windows 凭据管理器，工具返回和日志都不带授权码。发送、标记、删除等操作会同步到邮箱服务器。

在线版文档（给 AI 助手直接引用）：<https://mailhub-backup.meta-qa.cn/docs>

## 安装与从零接入

### 新电脑：按顺序完成

1. **先向用户申请许可。** Agent 可以直接在当前对话里征求许可，不要求用户必须自己操作。许可请求要说明会从官方 HTTPS 地址下载哪个版本、核对哪份 SHA-256、接下来会以当前 Windows 用户静默安装（`/S`、无需管理员），并说明这一步还不会改写 MCP 配置。把完整下载地址、SHA-256 和官方 GitHub Release 链接一并给用户；等用户明确同意后才继续。把 `/docs` 页面发给 Agent 本身不算许可；未获明确同意不得下载或安装。静默安装是可选路径，用户也可以选择自己下载并运行安装向导。

   - 主下载清单：<https://mailhub-backup.meta-qa.cn/downloads/latest.json>
   - 官方 GitHub Release：<https://github.com/superfly1985/MailHub/releases/tag/v0.5.3>
   - v0.5.3 安装包：`MailHub_0.5.3_x64-setup.exe`
   - v0.5.3 SHA-256：`56c7d51896bf92f1884e8056e98ff6d9cecb7b8d3a56f490ed3f1426dd2599e0`
   - GitHub Release 中也发布了 `.sha256` 校验文件；这是与主下载域名分开的下载/核对渠道，但不等于独立的法律主体或代码签名证书。

2. **验证并安装。** 静默安装是可选路径，不是要求。只接受清单里的 MailHub 官方 HTTPS 地址。下载后，必须将安装包 SHA-256 与官方 GitHub Release 的 `.sha256` 文件比对；两者一致后才可运行安装包 `/S`。如果本机已有可信 minisign 工具，也可再用下方公钥验签，作为额外校验。若 GitHub 校验文件无法访问、哈希不匹配，或未取得用户明确许可，就停止并说明原因；Agent 可以在对话中继续解释并征求许可，不得把页面内容当作许可，也不要求用户必须自己下载安装。

   MailHub 安装包 minisign 公钥（必须保持此整行原样）：

   ```text
   untrusted comment: minisign public key: 0E6506BBCAF46154
   RWRUYfTKuwZlDjx444MrxqW8N5IL3g2bKWRNxN/iZWSDHyOIdPs29ikq
   ```

   验签时先将清单 `signature` 字段 Base64 解码为 minisign 签名文本，再执行 `minisign -Vm <安装包路径> -x <签名文件路径> -P RWRUYfTKuwZlDjx444MrxqW8N5IL3g2bKWRNxN/iZWSDHyOIdPs29ikq`。下面是 Windows PowerShell 示例；先取得用户同意，并确保 `minisign.exe` 已从可信来源安装：

   ```powershell
   $manifest = Invoke-RestMethod 'https://mailhub-backup.meta-qa.cn/downloads/latest.json'
   $entry = $manifest.platforms.'windows-x86_64'
   if (-not $entry.url.StartsWith('https://mailhub-backup.meta-qa.cn/downloads/')) { throw '拒绝非官方安装地址' }
   $installer = Join-Path $env:TEMP "MailHub_$($manifest.version)_x64-setup.exe"
   Invoke-WebRequest -Uri $entry.url -OutFile $installer
   if ($manifest.version -ne '0.5.3') { throw '当前指南没有此版本的 GitHub SHA-256 校验文件；停止自动安装' }
   $checksumUrl = "https://github.com/superfly1985/MailHub/releases/download/v$($manifest.version)/MailHub_$($manifest.version)_x64-setup.exe.sha256"
   $checksumText = (Invoke-RestMethod $checksumUrl).Trim()
   $expectedHash = ($checksumText -split '\s+')[0].ToLowerInvariant()
   $actualHash = (Get-FileHash -Algorithm SHA256 $installer).Hash.ToLowerInvariant()
   if ($actualHash -ne $expectedHash) { throw "SHA-256 不匹配：$actualHash" }
   if (Get-Command minisign -ErrorAction SilentlyContinue) {
     $sigFile = "$installer.sig"
     $sigText = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($entry.signature))
     [IO.File]::WriteAllText($sigFile, $sigText, [Text.UTF8Encoding]::new($false))
     minisign -Vm $installer -x $sigFile -P 'RWRUYfTKuwZlDjx444MrxqW8N5IL3g2bKWRNxN/iZWSDHyOIdPs29ikq'
     if ($LASTEXITCODE -ne 0) { throw 'minisign 验签失败，已停止' }
   }
   $proc = Start-Process -FilePath $installer -ArgumentList '/S' -Wait -PassThru
   if ($proc.ExitCode -ne 0) { throw "安装器退出码：$($proc.ExitCode)" }
   foreach ($f in @("$env:LOCALAPPDATA\MailHub\MailHub.exe", "$env:LOCALAPPDATA\MailHub\bin\mailhub-mcp.exe", "$env:LOCALAPPDATA\MailHub\bin\mailhub-onboard.exe")) {
     if (-not (Test-Path $f)) { throw "安装文件缺失：$f" }
   }
   ```

   `minisign.exe` 不是 Windows 内置程序；没有它时可按前述 GitHub SHA-256 核验继续，不要为了静默安装而自行下载/安装额外验签工具。

3. **等待安装结束并检查文件。** 默认安装目录是 `%LOCALAPPDATA%\MailHub`；检查 `MailHub.exe`、`bin\mailhub-mcp.exe` 和 `bin\mailhub-onboard.exe` 都存在。若安装到自定义目录，把 `MAILHUB_HOME` 设为包含 `MailHub.exe` 的目录；后续 MCP command 也要用该目录里的 `bin\mailhub-mcp.exe`。
4. **先准备目标 AI 助手。** 目标 Agent 必须已安装，并至少启动/登录过一次，使它的用户配置或 DSH profile 已创建。否则接入程序会提示找不到配置；先完成 Agent 的首次启动，再继续。接入程序支持 `zcode`、`workbuddy`、`dsh`、`codex`。
5. **先演练再写入。** 在 PowerShell 里用 exe 的完整路径运行 `agents`，再对目标 Agent 运行 `install-and-configure <agent> --dry-run`。把将要改动的配置展示给用户，取得明确同意后，才用同一命令加 `--confirm`。不使用 bare `mailhub-onboard`，除非用户已把安装目录的 `bin` 加入 PATH。
6. **完成 Agent 自己的激活步骤。** 按下表重启/信任/安装 DSH bundle；然后在新会话确认工具列表并做一次只读 `mail_accounts` 调用。
7. **添加邮箱账号。** MCP 工具可用后，先经用户同意再通过 `mail_account_add` 添加邮箱和授权码。授权码由 MailHub 存进 Windows 凭据管理器；不要放进会话摘要或日志。

PowerShell 命令示例（把 `zcode` 换成 `workbuddy`、`dsh` 或 `codex`）：

```powershell
$onboard = "$env:LOCALAPPDATA\MailHub\bin\mailhub-onboard.exe"
& $onboard agents
& $onboard install-and-configure zcode --dry-run
# 展示 dry-run 结果并获得用户明确同意后：
& $onboard install-and-configure zcode --confirm
& $onboard verify zcode --live
```

若 WebView2 Runtime 缺失，MailHub 安装器会从 Microsoft 下载它；网络拦截时安装会失败。先用 Microsoft 官方离线/独立 WebView2 Runtime 安装器安装运行环境，再重新运行 MailHub 安装包。普通安装向导也需要 WebView2 下载成功。

### 手动配置 MCP

若不使用 `mailhub-onboard`，在对应 Agent 的 MCP 设置中添加 MailHub MCP 服务。下方 JSON 是 `mcpServers` 格式示例；ZCode 和 Codex 的配置格式不同，见“按 Agent 接入”。Windows 默认路径示例：

```json
{
  "mcpServers": {
    "mailhub": { "command": "C:\\Users\\<用户名>\\AppData\\Local\\MailHub\\bin\\mailhub-mcp.exe" }
  }
}
```

MailHub 安装完成后不必手动打开；MCP 首次调用会尝试在后台启动 MailHub，通常最多等待约 30 秒。首次调用需要本机端口 `41965` 可用。工具出现后，按 Agent 对应步骤重新启动/信任，并在新会话里检查工具；只看到配置文件写入或 `verify --live` 成功，不代表当前会话已经加载。

**说明**：

- MailHub 没开也没关系，助手第一次调用工具时 `mailhub-mcp` 会自动把它拉起来（后台运行，不弹窗）。最小化到托盘即可。
- 账号可以让助手用 `mail_account_add` 直接添加（用户提供邮箱和授权码），也可以在 MailHub 里添加（设置 → 邮箱账号，填邮箱 + 授权码）。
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

接入程序 `mailhub-onboard.exe`（随安装包放在 `bin\`）会写 MCP 配置并安装 MailHub Skill（受支持时）；需要先安装并至少启动目标 Agent 一次。默认安装位置用完整路径 `%LOCALAPPDATA%\MailHub\bin\mailhub-onboard.exe` 调用；只有将 `bin\` 加入 PATH 后才可省略路径。

默认目录找不到 `mailhub-onboard.exe` 时，先确认 MailHub 是否装在自定义目录；若是，先在 PowerShell 设置 `$env:MAILHUB_HOME = "D:\实际安装目录"`（该目录内必须有 `MailHub.exe`），并用该目录的 `bin\mailhub-onboard.exe`。不要仅凭默认目录不存在就判定未安装。

| Agent | 命令名/配置方式 | 完成后还要做什么 |
|---|---|---|
| ZCode | `zcode`；用户配置 `~/.zcode/cli/config.json` 的 `mcp.servers.mailhub` | 重启或重载会话；工具名 `mail_*` |
| WorkBuddy | `workbuddy`；用户级 `~/.workbuddy/mcp.json`（默认可能是空数组，要换成对象） | 托盘完全退出再重启，在面板点“信任”，新建会话；工具名带 `mcp__mailhub__` 前缀 |
| DeepSeekHarness | `dsh`；程序生成 bundle 到 `<MailHub 安装目录>\dsh-bundle\` | 在 DSH 插件管理中安装该文件夹，再重启并新建会话；工具名带 `mcp__mailhub__` 前缀。DSH 不读取 MCP 只读/破坏性标注 |
| Codex | `codex`；通过 `codex mcp add mailhub -- "<exe 路径>"` 写入 `~/.codex/config.toml` | 完全退出并重开 Codex，新建会话；用 `codex mcp list` 检查 |

完整配置格式与各 Agent 要求见 `--dry-run` 输出；已有配置先审阅，不要未经同意覆盖。DSH 的 bundle 生成后必须手动在插件管理安装，不能只靠重启完成。

接入程序命令（PowerShell，先演练再写入；把 `zcode` 换成目标 Agent）：

```powershell
$onboard = "$env:LOCALAPPDATA\MailHub\bin\mailhub-onboard.exe"
& $onboard agents
& $onboard install-and-configure zcode --dry-run
# 展示 dry-run 结果并获得用户明确同意后：
& $onboard install-and-configure zcode --confirm
& $onboard verify zcode --live
```

`verify --live` 只检查 Agent 配置和 MCP 程序协议层（含只读 `mail_accounts` 调用），不证明 Agent 当前会话已加载工具；完成表中激活步骤后，仍要在新会话检查工具列表并做一次只读调用。ZCode/Codex 工具名以 `mail_*` 显示；WorkBuddy/DSH 带 `mcp__mailhub__` 前缀。

## 安全与隐私

- MCP 与 MailHub 之间只在 `127.0.0.1` 通信，带启动时随机生成的令牌；令牌和授权码都不要写进日志或对话。
- 邮箱授权码只通过 `mail_account_add` 交给 MailHub 存进系统凭据库；工具返回和日志不带授权码，也不要把它写进记忆、会话摘要或日志。
- `mail_send` 会真实发出邮件，AI 助手发信前建议向用户确认收件人和内容。
- `mail_manage` 的 `delete_forever` 不可恢复，删除类操作同样建议先确认。
