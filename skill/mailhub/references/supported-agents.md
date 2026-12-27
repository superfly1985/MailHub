# 支持的 Agent 与本机已验证的接入方式

四个首发目标都已在本机真机验证过（2026-12-27，MailHub 0.5.3，13 个工具）。接入程序按同样的方式生成配置，`command` 一律按本机实际安装位置生成。

## ZCode

- 配置：`~/.zcode/cli/config.json` → `mcp.servers.mailhub = {"type": "stdio", "command": "<exe 路径>"}`。
- Skill 目录：`~/.zcode/skills/mailhub/`（没有该目录但存在 `~/.agents/skills/` 时装到后者）。
- 生效：工具通常会在当前会话出现；若没有，再重载会话。工具名带 `mcp__mailhub__` 前缀。

## WorkBuddy（5.13.2 实测）

- 配置：`~/.workbuddy/mcp.json` → `mcpServers.mailhub = {"command": "<exe 路径>"}`。文件默认可能是空数组 `[]`，要换成对象；数组非空时程序会停下来给手动说明，不会硬改。
- 生效：`mcp.json` 只在启动时读一次，写完必须完全退出（托盘退出）重启；首次要在面板里点“信任”；旧会话不加载新工具，要新建会话。
- 工具名带 `mcp__mailhub__` 前缀。用户自己写的 `mcp.json` 不展开 `${VAR}` 占位符，路径要写实。

## DeepSeekHarness（0.3.0-rc.5 桌面版实测）

- 接入物：一个“纯配置 bundle”文件夹（`package.json` + `cordis.patch.yml`），插入官方 `@deepseek-ai/dsh-mcp-client`（stdio）。程序生成到 `<MailHub 安装目录>\dsh-bundle\`，由用户在 DSH 插件管理里安装。
- 关键参数：`serverName: mailhub`、`toolCallTimeoutMs: 660000`（MailHub 慢请求上限 600 秒 + 60 秒余量）、`failOnStartupError: true`、`startupTimeoutMs: 30000`。
- 工具名前缀 `mcp__mailhub__`。已知限制：DSH 不读取 MCP 的只读/破坏性标注，发信删除前的确认靠提示词；要硬性拦截需另配策略插件。

## Codex

- 注册：官方命令 `codex mcp add mailhub -- "<exe 路径>"`（写入用户全局配置 `~/.codex/config.toml` 的 `[mcp_servers.mailhub]`）。
- 已有条目时先 `codex mcp get mailhub` 核对，确认后才 remove + 重新 add；程序不静默覆盖。
- 生效：完全退出重开 Codex 并新建会话；`codex mcp list` 查注册状态。
- Codex 没有 Skill 目录，接入程序只写 MCP 配置。
