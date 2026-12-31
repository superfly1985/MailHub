# MailHub

本机收发邮件的小工具。Rust（Tauri 2）+ React，启动快、占资源少。

- **多账号**：网易 163 / 126 / yeah、QQ、Foxmail、新浪、139、189、阿里云、Gmail，以及任何支持 IMAP/SMTP 的邮箱。用授权码登录，可设默认发件账号。
- **收发与编辑**：收件、回复、转发、写新信，HTML 编辑器，附件，草稿自动保存，新邮件桌面通知。
- **找得快**：全文检索（中文按字命中），`from:` `to:` `subject:` `is:unread` `has:attachment` `after:7d` 这类写法，几万封也不卡。
- **本地通讯录**：手工添加、从邮件往来自动收集、和外部通讯录文件互相同步。
- **统计**：收发量、每日趋势、时段分布、来往最多的人。
- **本地 MCP**：自带的 `mailhub-mcp` 让 AI 助手收发邮件、检索、看统计、同步通讯录、添加邮箱账号。

## 安装和运行

安装包直接从下载页拿：**<https://mailhub-backup.meta-qa.cn/downloads/>**（也可以到 GitHub Releases 下载，两边是同一份）。

安装包是 NSIS，按当前用户安装，不需要管理员权限。关掉窗口会收到托盘，托盘菜单里退出。

**自动更新**：设置 → 通用 → 更新 → 检查更新。更新源主用自家下载页、GitHub Releases 兜底，更新包带内置完整性校验；检查到新版本后手动决定是否安装，装完重启生效。

从源码构建：

```bash
pnpm install
pnpm tauri build      # 安装包：target/release/bundle/nsis/MailHub_<版本>_x64-setup.exe
```

开发模式：`pnpm tauri dev`（第一次会把 MCP 服务编一遍 release，要几分钟）。

发版流程：`python scripts/release.py [--bump patch] [--push]` 写版本号和更新日志、打 tag，然后 `node scripts/publish-update.mjs` 构建、签名、上传更新源并发布 GitHub Release。

## 添加邮箱

设置 → 邮箱账号 → 添加。填邮箱地址和**授权码**（不是登录密码），其余按服务商自动带出。各家授权码的获取位置写在添加表单里，例如：

| 服务商 | 位置 |
| --- | --- |
| 163 / 126 / yeah | 网页版 设置 → POP3/SMTP/IMAP → 开启服务 → 新增授权密码 |
| QQ / Foxmail | 网页版 设置 → 账号与安全 → 开启 IMAP/SMTP 服务 → 生成授权码 |
| 新浪 | 网页版 设置 → 邮件收发 → 客户端授权码 |

授权码存在系统凭据库（Windows 凭据管理器），不写入任何文件。AI 助手也可以通过 MCP 的 `mail_account_add` 直接添加账号（用户提供邮箱和授权码），详见 [docs/MCP.md](docs/MCP.md)。

已针对国内服务商做过的处理：网易登录后先发 `ID` 命令（否则报 Unsafe Login）；网易节点池返回 `*.yeah.net` 证书时放宽主机名校验；每个账号只保持一条长连接，不反复登录（163 会限流）；新浪用系统 TLS（它不接受 rustls 的握手）。

## 接入 AI 助手（MCP）

设置 → MCP 接入，复制配置，粘到助手的 MCP 设置里：

```json
{
  "mcpServers": {
    "mailhub": { "command": "C:\\Users\\你\\AppData\\Local\\MailHub\\bin\\mailhub-mcp.exe" }
  }
}
```

MailHub 没开也没关系，助手第一次调用时会把它拉起来（后台运行，不弹窗）。

**一键接入**：先判断电脑是否已有 MailHub。`mailhub-onboard.exe` 随 MailHub 安装包提供，新电脑不能先运行它。Agent 可以在对话中申请明确许可，不要求用户必须自己手动安装；许可请求要写清官方来源、版本、SHA-256 和当前用户静默安装（`/S`，无需管理员），用户同意后才下载并安装。安装包哈希需和 GitHub Release 的 `.sha256` 文件核对。装好并确认 `MailHub.exe`、`bin\mailhub-mcp.exe`、`bin\mailhub-onboard.exe` 存在后，再用完整路径运行接入程序；先 `--dry-run`，用户确认后再 `--confirm`。

```powershell
$onboard = "$env:LOCALAPPDATA\MailHub\bin\mailhub-onboard.exe"
& $onboard agents                                        # ZCode / WorkBuddy / DSH / Codex 的接入状态
& $onboard install-and-configure zcode --dry-run         # 先看将改什么
& $onboard install-and-configure zcode --confirm         # 确认后写入，原配置自动备份
& $onboard verify all --live                             # 验证本机已检测到的 Agent（只读，不发邮件）
```

支持 ZCode、WorkBuddy、DeepSeekHarness、Codex（均已真机验证）；WorkBuddy 需要完全退出重启并点“信任”，DSH 需要在插件管理安装生成的 bundle。ZCode 工具名带 `mcp__mailhub__` 前缀，通常当前会话即出现；若没有再重载会话。新电脑安装时必须通过对话取得用户明确许可，并先核对 GitHub Release 发布的 SHA-256；完整步骤见 [docs/MCP.md](docs/MCP.md)。

每个工具的完整参数说明在 [docs/MCP.md](docs/MCP.md)；在线版给用户和 AI 助手共同参考：<https://mailhub-backup.meta-qa.cn/docs>（Markdown 版：[/docs.md](https://mailhub-backup.meta-qa.cn/docs.md)）

| 工具 | 做什么 |
| --- | --- |
| `mail_accounts` | 账号、连接状态、是否已存授权码、未读数、各账号的文件夹 |
| `mail_account_add` | 添加/更新邮箱账号（邮箱 + 授权码），保存后测收发连接 |
| `mail_list` | 按文件夹翻邮件（收件箱 / 已发送 / 草稿 / 已删除 / 垃件 / 归档） |
| `mail_search` | 搜索：关键字、发件人、日期范围、是否带附件 |
| `mail_read` | 读一封邮件的正文和附件列表（不标已读） |
| `mail_send` | 发信：收件人、抄送、密送、正文、本地附件；`reply_to` 回信 |
| `mail_manage` | 标已读 / 未读、星标、删除、彻底删除、移动、下载完整正文 |
| `mail_contacts` | 通讯录查、增、改、删、批量打标签，和外部通讯录 import / export |
| `mail_groups` | 邮件组（群发收件人集合）：建组、改组、删组，随云端备份同步 |
| `mail_stats` | 收发统计 |
| `mail_sync` | 立即收取新邮件 |
| `mail_save_attachment` | 把附件存成本地文件 |
| `mail_backup` | 云端备份账号：注册 / 登录 / 上传 / 恢复 |

## 目录

```
crates/mailhub-core    核心库：IMAP/SMTP、同步引擎、SQLite + 全文索引、本地 HTTP 接口
crates/mailhub-mcp     MCP 服务（stdio），桥接到正在运行的 MailHub
crates/mailhub-backupd 在线备份服务端（零知识密文存储，管理走 SSH 命令行或 /admin 网页后台）
src-tauri              桌面壳：窗口、托盘、通知、开机自启
src                    界面（React + Tailwind）
scripts/mcp-sidecar.mjs 开发 / 打包前把 mailhub-mcp 编出来
```

界面、本地 HTTP、MCP 三者共用同一套接口（`mailhub_core::http::router`）。界面通过进程内调用走它，MCP 通过 `127.0.0.1:<端口>` + 令牌走它。令牌每次启动随机生成，写在数据目录的 `runtime.json`。

## 数据

默认在 `%LOCALAPPDATA%\MailHub`：`mailhub.db`（索引和正文）、`mail\`（原始 .eml）、`files\`（附件）、`logs\`。可用环境变量 `MAILHUB_DATA_DIR` 改位置；也可以在 设置 → 通用 → 数据 里「更改位置」，确认迁移后重启自动搬家（同盘符瞬间完成）。

**备份与恢复**：设置 → 云端与备份 → 备份与恢复。备份文件（`.mailhubbak`）里有账号配置、授权码、通讯录、邮件组、本地文件夹、规则、邮件归类、设置偏好和云端绑定信息（不含令牌/密码），先压缩再用密码加密（PBKDF2 + AES-256-GCM）；换电脑恢复时按邮箱对上现有账号，不会重复，删除操作通过墓碑同步，草稿不参与同步，分栏比例和折叠账号只存本机。忘了密码就取不回授权码。

**在线备份**：设置 → 云端与备份 → 云端账号。注册/登录云端账号后，备份密文存到自己的服务器（mailhub-backupd）；密码只在本机参与密钥派生。账号、授权码、通讯录资料、邮件组、本地文件夹、规则、归类、设置偏好有变化时自动上传（保留最近 5 个版本）；多设备改动先合并再上传，删除会跨设备传播，草稿和联系人来往统计不同步，分栏比例和折叠账号只存本机。上传的备份先压缩再加密，本地设置按字段合并，待上传标记落库，启动后自动补传。

授权码存在系统凭据库（Windows 凭据管理器），不写入任何文件。搜索语法：`from:张三 发票 after:7d is:unread has:attachment subject:"项目 周报"`。

## 开发

```bash
cargo test                                  # 核心库单测 + 假 IMAP 服务器集成测试
pnpm typecheck && pnpm build                # 界面
cargo run -p mailhub-core --example mock_servers   # 本机假 IMAP(41993)+SMTP(41025)，不用真实邮箱就能跑通全流程
cargo run -p mailhub-core --example provider_smoke # 不登录，检查到各家服务商的收信 / 发信连接和 TLS 握手；可跟服务商 id，如 `-- 163 qq`
cargo run -p mailhub-app --example gen_icon && pnpm tauri icon src-tauri/app-icon.png   # 重新生成图标
```
