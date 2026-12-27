# 在 Codex 中接入 MailHub MCP

先确认 MailHub 已安装，并且安装目录下存在 `bin\mailhub-mcp.exe`。在 PowerShell 里运行：

```powershell
codex mcp add mailhub -- "$env:LOCALAPPDATA\MailHub\bin\mailhub-mcp.exe"
codex mcp get mailhub
```

`codex mcp add` 会把服务注册到当前 Windows 用户的 Codex 全局配置中。若提示 `mailhub` 已存在，先用 `codex mcp get mailhub` 检查现有配置，再决定是否执行 `codex mcp remove mailhub` 后重新添加。

完全退出并重新打开 Codex，再新建会话加载 MCP 工具。可以在会话中查看是否出现 `mail_accounts`、`mail_search` 等 `mail_*` 工具。`codex mcp list` 可检查注册状态，`codex mcp get mailhub` 可查看该服务的命令路径和启用状态。

在本机验证过的安装路径为 `%LOCALAPPDATA%\MailHub\bin\mailhub-mcp.exe`。直接向该程序发送 MCP `initialize` 和 `tools/list` 请求，返回协议版本 `2025-06-18`、服务版本 `0.4.1` 和 13 个工具。该检查只验证 MCP 启动及工具清单，不会访问邮箱账号或验证 MailHub 主程序的连接。
