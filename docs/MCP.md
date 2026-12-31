# MailHub MCP 使用说明

MailHub 是 Windows 本机邮件客户端。它自带一个 MCP 服务（`mailhub-mcp`），AI 助手接入后可以：列邮件、搜邮件、读信、发信、标记/移动/删除、添加/更新邮箱账号、管理联系人和邮件组、看统计、立即同步、管理云端备份。

**数据边界**：MCP 与 MailHub 通过本机回环地址（127.0.0.1）通信。邮件正文和附件不会上传到 MailHub 备份服务器；邮箱同步、从邮箱取完整正文/附件时会连接邮箱服务器，云端备份会连接 MailHub 备份服务器，保存附件会写入本地文件。邮箱授权码由 MailHub 存进 Windows 凭据管理器，工具返回和日志都不带授权码。发送、标记、删除等操作会同步到邮箱服务器。

在线接入文档（用户与 Agent 参考）：<https://mailhub-backup.meta-qa.cn/docs>

**给 AI 助手**：你的阅读工具可能把本页缓存成旧版。动手前先重新请求一次本页；安装一律用下方「安装脚本」（脚本实时拉取 latest.json，版本与校验以它为准），流程文字若与脚本行为不符，以脚本为准。

## 安装与从零接入

### 新电脑：按顺序完成

1. **先向用户申请许可。** Agent 可以直接在当前对话里征求许可，不要求用户必须自己操作。许可请求要说明官方 HTTPS 下载地址、清单版本和 SHA-256、即将执行的当前用户静默安装（`/S`、无需管理员）。**一次许可可以同时覆盖「下载安装」和「写入 MCP 配置」两步**：在请求里说清两步各自做什么，用户同意后连续执行，dry-run 结果照常展示（见第 5 步）。等用户明确同意后才动手。把 `/docs` 发给 Agent 本身不算许可；静默安装是可选路径。

   - 主下载清单：<https://mailhub-backup.meta-qa.cn/downloads/latest.json>（官方源，校验以它为准）
   - 历史版本与逐版本 SHA-256：<https://mailhub-backup.meta-qa.cn/downloads/versions.json>（从 0.5.4 起逐版登记）
   - GitHub Releases 是兜底下载源，不是校验环节的硬性前置——GitHub 连不上的网络很常见，不要因为它走不下去

2. **用 Windows 内置工具核对 SHA-256。** 校验只用 SHA-256，口径是「官方源为主」：

   - **必须**：主站清单的 `platforms["windows-x86_64"].sha256` 与本机 `Get-FileHash` 结果一致；
   - **建议**：再用主站同目录的独立校验文件 `MailHub_<版本>_x64-setup.exe.sha256` 交叉核对一次；
   - **可选**：GitHub 兜底源的 `.sha256` 只在能访问时核对（给请求设 10 秒超时），连不上就向用户说明并继续，不算失败；核对不一致仍然必须停止。

   清单缺少 SHA-256 或哈希不一致时，停止自动安装并在对话里说明。清单里的 `signature` 字段和 Release 资产里的 `.sig` 文件是客户端自动更新协议内部使用的，安装校验用不到，不要为此安装 minisign 之类的工具。完整安装脚本统一放在下方「安装脚本」一节（顶层代码块，不嵌在列表里，方便子代理完整提取）。

3. **等待安装结束并检查文件。** 默认安装目录是 `%LOCALAPPDATA%\MailHub`；检查 `MailHub.exe`、`bin\mailhub-mcp.exe` 和 `bin\mailhub-onboard.exe` 都存在。若安装到自定义目录，把 `MAILHUB_HOME` 设为包含 `MailHub.exe` 的目录；后续 MCP command 也要用该目录里的 `bin\mailhub-mcp.exe`。
4. **先准备目标 AI 助手。** 目标 Agent 必须已安装，并至少启动/登录过一次，使它的用户配置或 DSH profile 已创建。否则接入程序会提示找不到配置；先完成 Agent 的首次启动，再继续。接入程序支持 `zcode`、`workbuddy`、`dsh`、`codex`。
5. **先演练再写入。** 在 PowerShell 里用 exe 的完整路径运行 `agents`，再对目标 Agent 运行 `install-and-configure <agent> --dry-run`，把将要改动的配置原样展示给用户。第 1 步的许可已覆盖写配置时，展示 dry-run 后直接加 `--confirm` 执行，不用再问一遍；dry-run 显示的内容和许可时说好的不一致（比如要覆盖已有配置、指向别的安装目录），就停下来重新确认。不使用 bare `mailhub-onboard`，除非用户已把安装目录的 `bin` 加入 PATH。
6. **完成 Agent 自己的激活步骤。** 按下表重启/信任/安装 DSH bundle，然后检查工具列表并做一次只读 `mail_accounts` 调用（ZCode 通常当前会话即可见，没有再重载会话；WorkBuddy、DSH、Codex 要新建会话后再查）。
7. **添加邮箱账号。** 优先请用户在 MailHub 界面里添加（设置 → 邮箱账号 → 右上角「添加邮箱」），授权码不经过对话，不会留在会话记录里。用户明确想让 Agent 代填时，才经用户同意后用 `mail_account_add` 传邮箱和授权码。授权码由 MailHub 存进 Windows 凭据管理器；不要放进会话摘要或日志；走对话传授权码的话，提醒用户之后可以在界面或工具里换掉。

### 安装脚本：下载、SHA-256 校验、静默安装

```powershell
$ProgressPreference = 'SilentlyContinue'   # otherwise Invoke-WebRequest draws a slow progress bar
$manifest = Invoke-RestMethod -TimeoutSec 15 'https://mailhub-backup.meta-qa.cn/downloads/latest.json'
$entry = $manifest.platforms.'windows-x86_64'
if (-not $entry.url.StartsWith('https://mailhub-backup.meta-qa.cn/downloads/')) { throw 'refusing non-official download url' }
if (-not $entry.sha256) { throw 'manifest has no sha256 - stop' }
Write-Host "manifest version: $($manifest.version)"
Write-Host "manifest sha256 : $($entry.sha256)"
$manifestHash = $entry.sha256.ToLowerInvariant()
$installer = Join-Path $env:TEMP "MailHub_$($manifest.version)_x64-setup.exe"
Write-Host "downloading installer (about 8 MB)..."
Invoke-WebRequest -TimeoutSec 300 -Uri $entry.url -OutFile $installer
Write-Host "downloaded $((Get-Item $installer).Length) bytes - verifying sha256..."
$fileHash = (Get-FileHash -Algorithm SHA256 $installer).Hash.ToLowerInvariant()
if ($fileHash -ne $manifestHash) { throw 'installer sha256 does not match the manifest - stop' }
# cross-check 1 (recommended, non-blocking): the standalone checksum file on the official site
$siteChecksum = $manifestHash
try {
  $siteChecksumUrl = "https://mailhub-backup.meta-qa.cn/downloads/MailHub_$($manifest.version)_x64-setup.exe.sha256"
  $siteChecksum = ((Invoke-RestMethod -TimeoutSec 15 $siteChecksumUrl) -split '\s+')[0].ToLowerInvariant()
} catch { Write-Warning 'official-site checksum file unreachable - skipped (manifest check already passed)' }
# cross-check 2 (optional, non-blocking): GitHub fallback checksum; unreachable -> skip
$ghChecksum = $manifestHash
try {
  $ghUrl = "https://github.com/superfly1985/MailHub/releases/download/v$($manifest.version)/MailHub_$($manifest.version)_x64-setup.exe.sha256"
  $ghChecksum = ((Invoke-RestMethod -TimeoutSec 10 $ghUrl) -split '\s+')[0].ToLowerInvariant()
} catch { Write-Warning 'github fallback unreachable - skipped (official-site checks are sufficient)' }
if ($siteChecksum -ne $manifestHash -or $ghChecksum -ne $manifestHash) { throw 'cross-check mismatch - stop' }
Write-Host "all available checks passed - installing silently (no window, usually 20-40s)..."
$proc = Start-Process -FilePath $installer -ArgumentList '/S' -Wait -PassThru
if ($proc.ExitCode -ne 0) { throw "installer exit code: $($proc.ExitCode)" }
Write-Host "installer finished - checking installed files..."
foreach ($f in @("$env:LOCALAPPDATA\MailHub\MailHub.exe", "$env:LOCALAPPDATA\MailHub\bin\mailhub-mcp.exe", "$env:LOCALAPPDATA\MailHub\bin\mailhub-onboard.exe")) {
  if (-not (Test-Path $f)) { throw "missing file: $f" }
}
Write-Host "MailHub $($manifest.version) installed OK"
```

上面的脚本刻意只用 ASCII：Windows PowerShell 5.1 会把**无 BOM 的 UTF-8** .ps1 按 ANSI/GBK 解码，脚本里的中文会把引号「吃掉」直接语法错误（记事本、VS Code 默认都是无 BOM）。你自己写 .ps1 时同样要么只用 ASCII，要么保存成带 BOM 的 UTF-8。报错文案是英文不影响排障，语义与正文说明一一对应。

PowerShell 命令示例（把 `zcode` 换成 `workbuddy`、`dsh` 或 `codex`）：

```powershell
$onboard = "$env:LOCALAPPDATA\MailHub\bin\mailhub-onboard.exe"
& $onboard check
& $onboard agents
& $onboard install-and-configure zcode --dry-run
# show the dry-run output, get explicit user consent, then run:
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

MailHub 安装完成后不必手动打开；MCP 首次调用会尝试在后台启动 MailHub 并等到就绪再返回（通常几秒，慢机器冷启动最多等约 60 秒），没等到会明确提示「请重试」，重试一次即可。首次调用需要本机端口 `41965` 可用。工具出现后，按 Agent 对应步骤重新启动/信任并检查工具列表（ZCode 当前会话通常即可，其他客户端新建会话）；只看到配置文件写入或 `verify --live` 成功，不代表当前会话已经加载。

**说明**：

- MailHub 没开也没关系，助手第一次调用工具时 `mailhub-mcp` 会自动把它拉起来（后台运行，不弹窗）。最小化到托盘即可。
- 账号可以让助手用 `mail_account_add` 直接添加（用户提供邮箱和授权码），也可以在 MailHub 里添加（设置 → 邮箱账号 → 右上角「添加邮箱」，填邮箱 + 授权码）。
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

邮件组、联系人、本地文件夹、规则和邮件归类随云端备份在多台电脑间同步：按更新时间取新，删除通过墓碑传播；联系人只同步资料和删除，来往统计留在本机；设置按字段时间戳合并；分栏比例、折叠账号等界面状态只存本机；换电脑恢复时归类会等对应邮件同步到位后自动补上。备份先压缩再加密；草稿不参与同步。

### mail_stats

`days`（默认 30）+ `account_id`。返回收发件数量、活跃时段、来往最多的人等。

### mail_sync

`account_id` 可选。触发一次立即同步并返回各账号同步状态。

### mail_save_attachment

`attachment_id`（来自 `mail_read` 的 `attachments[].id`）+ `path`（目录用原文件名，或完整文件路径；不填存到 MailHub 附件目录）。返回保存后的文件路径。

### mail_backup

`action`：`status`（登录和同步状态）| `register`（注册云端账号并开始备份）| `login`（换电脑后在本机登录已有账号）| `logout` | `upload`（立即上传）| `restore`（把服务器备份恢复到本机）| `change_password` | `unlink`（删除云端账号；`delete_cloud=true` 时必须同时传用户的云端 `password`，服务端校验通过才删）。

备份是零知识的：服务器只存密文，密码不出本机。恢复时本机已有的数据按邮箱对账号合并、通讯录取并集，不会覆盖丢失。

## 按 Agent 接入（四家均已真机验证，2026-12-27）

接入程序 `mailhub-onboard.exe`（随安装包放在 `bin\`）会写 MCP 配置并安装 MailHub Skill（受支持时）；需要先安装并至少启动目标 Agent 一次。默认安装位置用完整路径 `%LOCALAPPDATA%\MailHub\bin\mailhub-onboard.exe` 调用；只有将 `bin\` 加入 PATH 后才可省略路径。

默认目录找不到 `mailhub-onboard.exe` 时，先确认 MailHub 是否装在自定义目录；若是，先在 PowerShell 设置 `$env:MAILHUB_HOME = "D:\实际安装目录"`（该目录内必须有 `MailHub.exe`），并用该目录的 `bin\mailhub-onboard.exe`。不要仅凭默认目录不存在就判定未安装。

| Agent | 命令名/配置方式 | 完成后还要做什么 |
|---|---|---|
| ZCode | `zcode`；用户配置 `~/.zcode/cli/config.json` 的 `mcp.servers.mailhub` | 工具名为 `mcp__mailhub__mail_*`；通常当前会话即可见，若没有出现再重载会话 |
| WorkBuddy | `workbuddy`；用户级 `~/.workbuddy/mcp.json`（默认可能是空数组，要换成对象） | 托盘完全退出再重启，在面板点“信任”，新建会话；工具名带 `mcp__mailhub__` 前缀 |
| DeepSeekHarness | `dsh`；程序生成 bundle 到 `<MailHub 安装目录>\dsh-bundle\` | 在 DSH 插件管理中安装该文件夹，再重启并新建会话；工具名带 `mcp__mailhub__` 前缀。DSH 不读取 MCP 只读/破坏性标注 |
| Codex | `codex`；通过 `codex mcp add mailhub -- "<exe 路径>"` 写入 `~/.codex/config.toml` | 完全退出并重开 Codex，新建会话；用 `codex mcp list` 检查 |

完整配置格式与各 Agent 要求见 `--dry-run` 输出；已有配置先审阅，不要未经同意覆盖。DSH 的 bundle 生成后必须手动在插件管理安装，不能只靠重启完成。

接入程序命令（PowerShell，先演练再写入；把 `zcode` 换成目标 Agent）：

```powershell
$onboard = "$env:LOCALAPPDATA\MailHub\bin\mailhub-onboard.exe"
& $onboard check
& $onboard agents
& $onboard install-and-configure zcode --dry-run
# show the dry-run output, get explicit user consent, then run:
& $onboard install-and-configure zcode --confirm
& $onboard verify zcode --live
& $onboard diagnose
& $onboard remove zcode --dry-run
# after confirming the dry-run output:
& $onboard remove zcode --confirm
```

`check` 检查 MailHub/MCP 安装与协议；`diagnose` 输出脱敏诊断；`remove` 先演练、确认后移除接入程序写入的配置。`--no-install-client` 只在接入程序仍能运行、但 MailHub 主程序缺失（例如部分卸载）时阻止自动重装；全新电脑没有 `mailhub-onboard.exe`，不能用此选项来完成首次安装。

`verify --live` 只检查 Agent 配置和 MCP 程序协议层（含只读 `mail_accounts` 调用），不证明 Agent 当前会话已加载工具；完成表中激活步骤后，仍要在会话里检查工具列表并做一次只读调用（ZCode 当前会话通常即可，WorkBuddy、DSH、Codex 新建会话后查）。ZCode、WorkBuddy、DSH 都显示 `mcp__mailhub__mail_*` 前缀；Codex 的展示名称以它的 MCP 面板为准。

## 卸载与清理

从 0.5.5 版安装包起，卸载 MailHub 时安装器会自动收尾：

- 删除 Windows 凭据管理器里所有 MailHub 条目（邮箱授权码、云端备份凭据），删除注册表 `HKCU\Software\mailhub`；
- 用户数据（邮件库、邮件原文、附件）默认保留，位置写进 `%TEMP%\MailHub-uninstall-info.txt`——卸载界面的提示一闪而过，静默卸载没有窗口，以这个文件为准；
- 卸载界面勾选“删除应用数据”（或静默卸载加 `/DELETEAPPDATA`）时，连用户数据一起删除；数据目录若移到了别处，只删 MailHub 自己的数据项，不碰目录里的其他文件。

0.5.4 及更早版本卸载时不做上述清理、也没有任何提示：安装目录里的数据目录看起来像“残留”，不要当垃圾删——先跑一次收尾确认。旧卸载器只删主程序，`bin\mailhub-onboard.exe` 通常还在，可以直接：

```powershell
& "$env:LOCALAPPDATA\MailHub\bin\mailhub-onboard.exe" uninstall-cleanup                            # dry run: list only, change nothing
& "$env:LOCALAPPDATA\MailHub\bin\mailhub-onboard.exe" uninstall-cleanup --yes                      # clear credentials + registry, keep data and tell where
& "$env:LOCALAPPDATA\MailHub\bin\mailhub-onboard.exe" uninstall-cleanup --yes --purge-data         # also delete user data
```

`bin\mailhub-onboard.exe` 也被删掉的情况下手动收尾：凭据管理器里删掉以 `.MailHub` 结尾的条目；删除注册表键 `HKCU\Software\mailhub`；数据目录看安装目录里 `data-location.json` 指向的位置，没有指针文件就在 `%LOCALAPPDATA%\MailHub`。

## 安全与隐私

- MCP 与 MailHub 之间只在 `127.0.0.1` 通信，带启动时随机生成的令牌；令牌和授权码都不要写进日志或对话。
- 安装包未做 Authenticode 发布者签名，Windows 可能提示“未知发布者”；以 SHA-256 核对结果为准。
- 邮箱授权码只通过 `mail_account_add` 交给 MailHub 存进系统凭据库；工具返回和日志不带授权码，也不要把它写进记忆、会话摘要或日志。
- `mail_send` 会真实发出邮件，AI 助手发信前建议向用户确认收件人和内容。
- `mail_manage` 的 `delete_forever` 不可恢复，删除类操作同样建议先确认。
