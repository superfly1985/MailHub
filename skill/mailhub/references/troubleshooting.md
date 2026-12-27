# 故障排查

按“先程序、再配置、后邮箱”的顺序查。每一步都先说清楚查到了什么，再动手。

## 1. `mailhub-onboard check` 或工具调用报“连不上 MailHub 主程序”

- 看 MailHub 是否在运行（托盘有图标）。没开也没关系：第一次调用工具时 `mailhub-mcp.exe` 会自动把它拉起来（后台、不弹窗），最长等 60 秒（慢机器冷启动）。
- 找不到 `mailhub-onboard.exe` / `MailHub.exe`：这台电脑还没装客户端。按在线文档 <https://mailhub-backup.meta-qa.cn/docs.md> 的「安装与从零接入」先装 MailHub；Agent 若要下载并静默安装，必须先说明来源和安装动作并得到用户明确同意。未同意时只提供官方下载页。
- 静默安装失败：若系统缺少 WebView2 Runtime，安装器需要联网从 Microsoft 获取；受限网络下先安装官方 WebView2 Runtime 或使用普通安装向导。自定义安装位置时，启动接入程序前设置 `MAILHUB_HOME` 为包含 `MailHub.exe` 的目录。
- 检查 `<安装目录>\bin\mailhub-mcp.exe` 是否存在。路径被移动过就重新跑 `install-and-configure`，程序会把各 Agent 的 `command` 更新到新位置（先备份）。
- `mailhub-onboard diagnose` 给出脱敏的路径、版本和探测结果。

## 2. WorkBuddy 面板里看不到 mailhub

`mcp.json` 只在启动时读一次。写对配置后看不到，就是客户端没重启过：托盘右键完全退出，再打开；然后在 MCP 服务管理里点“信任”。不要靠反复改文件或反复点刷新。

## 3. Codex 里没有 mail_* 工具

- `codex mcp list` 看注册状态，`codex mcp get mailhub` 看路径对不对。
- 注册后要完全退出重开 Codex 并新建会话，旧会话不加载新工具。

## 4. DeepSeekHarness 里插件行红色 / 没有工具

- `failOnStartupError: true` 会让问题显式报出来：多半是 `command` 路径不对（换机器、换了安装位置）。重新生成 bundle（重新跑 `install-and-configure dsh`）并更新插件。
- 插件 active 只代表协议层正常；实际可用性要用 `mcp__mailhub__mail_accounts` 做一次只读冒烟。

## 5. 工具能列出，但账号状态是离线 / 未填写授权码

- `mail_accounts` 里 `has_credentials: false` = 该账号还没存授权码（常见于换电脑后云端恢复了配置）：用 `mail_account_add` 补录。
- 状态 message 里若是认证错误：授权码失效或填错，重新录入（已存在邮箱要征得用户同意后带 `update: true`）。
- 网易类报证书错误：让程序/配置走 `tls_mode: compat`（MailHub 默认已兼容网易节点池）。

## 6. 搜索不到刚收到的邮件

本地只搜已同步的邮件。先调 `mail_sync`，再搜。

## 7. 超时

- 普通请求 120 秒、读全文 200 秒、发信/全量同步/备份 600 秒是 MailHub 内部上限；DSH 外层已放宽到 660 秒。
- 超时只表示停止等待，不代表操作没有执行。发信、删除、备份上传这类非幂等操作超时后不要盲目重试，先查已发送/云端状态，或让用户确认。
