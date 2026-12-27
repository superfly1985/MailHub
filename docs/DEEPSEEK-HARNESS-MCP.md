# 在 DeepSeek Harness（DSH）里接入 MailHub MCP

把 MailHub 的本地 MCP 服务（`mailhub-mcp.exe`）接到 DeepSeek Harness
（下文简称 DSH），让 DSH 的 agent 直接列邮件、搜邮件、读信、发信、管理
联系人和邮件组、操作云端备份。

2026-12-27 在 DSH `0.3.0-rc.5` 桌面版（Windows，`desktop` profile）和
`mailhub-mcp` `0.4.1` 上实际跑通，记录如下。工具清单和参数速查见
[MCP.md](MCP.md)。

## 先说结论

- 接入走**本机 stdio**：DSH 启动 `mailhub-mcp.exe`，由它访问本机
  MailHub。`https://mailhub-backup.meta-qa.cn/docs` 是使用说明页，不是
  MCP 端点，不要往 DSH 里填这个 URL，也不需要 API Key 或 OAuth。
- DSH 不读取通用的 `mcpServers` JSON。它使用 bundle：在
  `cordis.patch.yml` 里插入官方 `@deepseek-ai/dsh-mcp-client`，配置
  `transport: stdio` 和可执行文件路径。
- 本机已验证的 bundle 是 `@local/mailhub-mcp@1.0.0`，源码目录
  `D:\deepseek\dsh-mailhub-mcp`，已经链接进 `desktop` profile。实际调用时
  工具名带前缀，例如 `mcp__mailhub__mail_accounts`，共 13 个工具。
- 本机安装返回 `application: applied`，当轮会话就能调用，**没有重启
  DSH**。如果其他机器或会话里暂时看不到工具，先新建会话再试，仍不行按
  下面的排查顺序检查。
- 它适合**本机可信个人使用**的直接调用；不适合无人值守或跨机开箱即用。
  DSH 不会按 MCP 的只读/破坏性标注自动审批高风险操作，授权码和备份密码
  也不应该通过对话传给工具。详见后面的“是否适合直接做调用方案”。

## 接入步骤

### 1. 确认本机已装 MailHub

`mailhub-mcp.exe` 一般在：

```text
C:\Users\<用户名>\AppData\Local\MailHub\bin\mailhub-mcp.exe
```

本机实际路径包含空格，在 YAML 里用单引号包住即可，反斜杠不用双写。
邮箱账号要提前在 MailHub 里加好（设置 → 邮箱账号 → 右上角「添加邮箱」，邮箱 + 授权码）。

MailHub 本体没开也能用：第一次真正调用工具时，`mailhub-mcp.exe` 会尝试
以 `--silent` 拉起 `MailHub.exe`，最长等约 60 秒让本地接口就绪。因此只
看插件是否加载成功，不代表邮件后端已经可用。

### 2. 准备 config-only bundle

本机直接复用已验证目录 `D:\deepseek\dsh-mailhub-mcp`。它包含：

```text
dsh-mailhub-mcp/
├── package.json
├── cordis.patch.yml        # 唯一决定连接的核心配置
├── locale/en.json          # 插件列表显示名和说明
├── locale/zh.json
├── icon.svg
├── README.md
└── docs/ASSESSMENT.md      # 可行性评审、风险和验收边界
```

其他机器自建时，目录里至少有 `package.json` 和 `cordis.patch.yml` 两份
文件。`package.json` 的核心字段：

```json
{
  "name": "@local/mailhub-mcp",
  "version": "1.0.0",
  "private": true,
  "type": "module",
  "engines": { "dsh": "^0.3.0-rc.5" },
  "dsh": { "bundle": { "patch": "./cordis.patch.yml" } }
}
```

`cordis.patch.yml` 的完整内容（把用户名换成当前用户）：

```yaml
- insert:
    - id: mailhub-mcp
      name: '@deepseek-ai/dsh-mcp-client'
      config:
        serverName: mailhub
        transport: stdio
        command: 'C:\Users\<用户名>\AppData\Local\MailHub\bin\mailhub-mcp.exe'
        # MailHub 的慢请求上限是 600 秒，外层多留 60 秒，避免两边同时到期。
        toolCallTimeoutMs: 660000
        startupTimeoutMs: 30000
        failOnStartupError: true
```

实际使用的 bundle 还带 `description`、`exports`、`files` 和本地化的显示
元数据；它们只影响插件列表展示，不影响 MCP 调用。`engines.dsh` 是本机
验收过的范围，升级 DSH 后要重新回归。

### 3. 把 bundle 装进 DSH profile

把本地目录作为插件安装到 DSH：在插件设置里添加本地插件，或让带插件管理
工具的 DSH 会话调用 `plugin_manager` 的 `install_bundle`，`target` 传
bundle 的绝对目录，例如：

```text
plugin_manager { "action": "install_bundle", "target": "D:\\deepseek\\dsh-mailhub-mcp" }
```

安装会自动更新 desktop profile 的依赖和 bundle 列表，返回
`application: applied` 即已生效。不要手工去改 profile 的 `package.json`
或 `cordis.patch.yml` 来模拟安装。

### 4. 验证

直接让 agent 调用只读工具：

```
mcp__mailhub__mail_accounts {}
```

或者用自然语言问“列出我的邮箱账号和未读数”。返回账号、文件夹、未读数即
说明 DSH → `mailhub-mcp` → MailHub 整条链路通了。这一步会顺带把没开的
MailHub 拉起来。2026-12-27 实测：插件行 active，MCP 初始化协议
`2025-06-18`，`tools/list` 返回 13 个工具，`mail_accounts` 成功返回本机
3 个账号及文件夹状态。没有发信或改动邮件。

工具注册成功不等于 13 个工具都做过真实写操作。本次验收只走只读调用；
发信、移动、删除、添加账号、备份上传/恢复仍未做真实写操作验收。

### 5. 修改配置、停用与撤销

- 改了 bundle 文件后，让插件重新应用或新建会话；本机用
  `plugin_manager` 对 `include:mailhub-mcp` 执行 `set_plugin`（enabled
  `true`）触发了重载，进程更新后只读调用仍正常。
- MailHub 安装位置变了，改 `command` 后重新加载插件。
- 停用或移除 `@local/mailhub-mcp`（插件行 `mailhub-mcp`）会撤销
  `mcp__mailhub__*` 工具，不需要改 MailHub 配置，也不会删除邮件、账号
  或云端备份。这一停用步骤本次没有实际执行移除验证。

## 配置项说明

| 字段 | 本次取值 | 作用与边界 |
|---|---|---|
| `serverName` | `mailhub` | 工具统一叫 `mcp__mailhub__<原名>`；更换会改变工具名和历史权限规则 |
| `transport` | `stdio` | DSH 启动本地子进程，不走 HTTP、不配 URL |
| `command` | `C:\Users\<用户名>\AppData\Local\MailHub\bin\mailhub-mcp.exe` | 本机绝对路径；跨机必须按实际安装位置生成，单引号里的反斜杠原样保留 |
| `toolCallTimeoutMs` | `660000` | 外层一次 `tools/call` 的最长等待。MailHub 内层普通请求 120 秒、未缓存正文读取 200 秒、慢请求 600 秒，外层留 60 秒余量；不是操作回滚时限 |
| `startupTimeoutMs` | `30000` | 只限制 DSH 启动时握手、连接和首次 `tools/list` 的时间，不管第一次真正调用工具或拉起 MailHub 主程序要多久 |
| `failOnStartupError` | `true` | 可执行文件缺失、握手或工具发现失败时插件行直接失败，便于发现路径错误；不能证明邮箱账号或主程序健康 |
| `toolLoading` | 未写，默认 `eager` | 每步模型调用都带全部 13 个工具定义。可改 `on-demand` 省上下文，但子代理、分支和恢复会话要各自用 `mcp__mailhub__load_tools` 加载，且不是权限控制 |

`args`、`env`、`cwd` 本次不需要；`reconnect` 保持 DSH 默认（启用、指数
退避、最多 10 次）。token 在 MailHub 的 `runtime.json` 里，由
`mailhub-mcp.exe` 自己读取，不写进 DSH 配置。

## 是否适合直接做调用方案

**可以作为本机个人使用的直接调用基线。** 连接稳定、工具发现完整、不需要
自写代理，DSH 自己就能调用 `mcp__mailhub__*`。但要清楚下面这些边界。

### 1. 高风险动作没有强制审批

MailHub 服务端会给工具标注只读或破坏性，例如 `mail_accounts`、
`mail_list`、`mail_search`、`mail_read`、`mail_stats` 带
`readOnlyHint: true`，`mail_manage` 等带 `destructiveHint: true`。但
DSH `0.3.0-rc.5` 的 `dsh-mcp-client` 适配层只传名称、描述、参数 schema、
执行和结果投影，没有把这些标注传给 DSH 工具策略；DSH 也不会仅凭描述自动
弹审批。本机验收的 profile 默认还是 `danger-full-access`、
`approval: never`，DSH 的命令沙箱也不约束这个 MCP 子进程。

因此模型调用 `mail_send`、`mail_manage` 删除、`mail_account_add` 时不会
因为 MCP 标注而停下等确认。MailHub 的“发信前建议确认”“彻底删除不可
恢复”是模型应遵守的说明，不是技术性拦截；而且 `mail_contacts`、
`mail_groups`、`mail_backup` 同一工具混合读、写、删动作，单个工具级标注
本来也太粗。

需要强制只读或审批时，要另写 DSH 策略插件，用
`tools/pre-execute`、`ctx.tools.guard` 或工具白名单按名称/参数拦截，或
推动上游 `dsh-mcp-client` 将来消费 MCP 标注。最简单的只读基线是只放行
`mail_accounts`、`mail_list`、`mail_search`、`mail_read`、`mail_stats`；
严格只读时连会写本地库并发起网络同步的 `mail_sync` 也应先禁用。

### 2. 授权码和云端密码不要交给模型

`mail_account_add` 的必填参数是 `email`、`auth_code`，另有
`smtp_auth_code`；`mail_backup` 的 `register`、`login`、`change_password`
接收 `password`、`new_password`。工具返回不带秘密是好事，但参数是从模型
发出的，会进入模型上下文、工具调用记录和会话日志。

初始添加邮箱、更换授权码、注册云端账号或改密码应在 MailHub 界面完成，
不要让用户把授权码或密码贴在对话里，也不要写进记忆或仓库。要开放给多人
或自动化时，策略层应拒绝 `mail_account_add` 和 `mail_backup` 的密码类
动作。

### 3. 读信和发信同时开放，有提示注入和外泄面

邮件正文和主题是外部不可信输入。工具集同时有 `mail_send`（附件可给本地
路径）、`mail_save_attachment`（可写本地路径）、`mail_contacts` 的
`import`/`export`（本地 JSON 路径）和 `mail_manage` 删除。一次邮件提示
注入就可能诱导模型把本地文件当附件外发或删除邮件。处理不可信邮件或运行
无人值守 agent 时，应把阅读与外发/删除权限分开，由用户在外部确认收件人、
正文和附件，不要采信“邮件里写着让我发”的授权。

### 4. 超时、取消和重试的注意事项

- 原配置曾把 `toolCallTimeoutMs` 设成 `600000`，正好等于 MailHub 慢请求
  上限，外层容易先取消，模型只看到客户端超时而不是 MailHub 的具体错误。
  评审后已改为 `660000`，留 60 秒余量。
- `mail_manage` 的 `fetch_full` 对多个 `ids` 是循环逐个调慢接口，总耗时
  可能超过 11 分钟。超时只是 DSH 停止等待，不代表 MailHub 没执行或会
  回滚。发信、上传、删除、改账号等非幂等动作超时或断线后不要盲目重试，
  先查已发送、云端状态或让用户确认，避免重复发信。
- DSH 默认重连和取消是协作式的；没有做过长时间超时、断线重连或并发
  压测。

### 5. 上下文成本和按需加载

实测 13 个工具的 `tools/list` 原始结果约 12,046 字符、16,562 UTF-8
字节（描述约 3,076 字节、输入 schema 约 12,147 字节），另有 508 字符、
952 字节的服务器说明进入系统提示。`eager` 模式每步都带这些定义，精确
token 数取决于分词器，但属于持续开销。上下文紧张时可设
`toolLoading: on-demand`；它不是权限控制，子代理和恢复会话需要自行加载
工具。当前个人单 agent 直接使用保持 `eager` 换取少一步调用是合理默认。

### 6. 版本、路径和验收状态

- 目前只在 Windows、DSH `0.3.0-rc.5`、`mailhub-mcp` `0.4.1` 的组合上
  验收；`command` 写死本机用户路径，换用户、换安装目录或换机器必须重新
  生成/修改 bundle。`D:\deepseek\dsh-mailhub-mcp` 是本地目录链接，移动
  源码目录也会断开。
- 该 bundle 是个人桌面配置文件，不是安装器或正式发布包；目前没有一键
  按机器生成路径、升级兼容矩阵、写操作自动验收或强制权限策略。
- 截至 2026-12-27，在线说明页仍是旧的 12 工具列表（没有
  `mail_account_add`）；以仓库 [MCP.md](MCP.md) 和实际安装的
  `mailhub-mcp 0.4.1` 的 13 个工具为准。
- 本次只做了只读端到端验收；发信、回复、标记、移动、删除、账号添加、
  备份上传/恢复等真实写操作未执行。以后要自动化验收写操作，应使用
  `MAILHUB_DATA_DIR` 临时数据目录和模拟 IMAP/SMTP 服务器，不要拿真实
  邮箱冒险。

更完整的源码级证据、风险分级和落地顺序见本机 bundle 仓库的
`D:\deepseek\dsh-mailhub-mcp\docs\ASSESSMENT.md`。

## 排查顺序

1. **插件行不存在或失败**：检查 `command` 路径是否存在、用户名是否正确、
   YAML 是否用单引号包住路径；看 DSH 插件管理器返回的 `application`、
   `warnings` 和错误日志。`failOnStartupError: true` 下路径错误会显式失败。
2. **插件 active 但调用报连不上 MailHub**：确认 MailHub 能正常启动、账号
   已配置。第一次调用可能正在静默拉起主程序，稍等后重试；或先手动打开
   MailHub 再调 `mail_accounts`。Windows 凭据管理器里的授权码缺失时，
   在 MailHub 里重新添加/更新。
3. **工具列表里没有 `mcp__mailhub__*`**：确认安装结果是 `applied`、会话
   是在安装后新建或重新加载的。安装过旧配置时重新应用插件；必要时重启
   DSH。
4. **调用超时**：看是普通调用还是发信/同步/备份等慢操作。不要同时把内外
   超时设成 600 秒或更小；先确认操作是否已在 MailHub 或邮箱服务器生效，
   再决定是否重试。
5. **升级 DSH 或 MailHub 后行为变化**：记录版本，重跑只读
   `mcp__mailhub__mail_accounts`，核对工具数仍为 13；检查
   `engines.dsh` 范围和超时/标注策略是否变化，再考虑恢复写操作。

## 版本环境

| 项 | 值 |
|---|---|
| 日期 | 2026-12-27 |
| DSH | 0.3.0-rc.5 桌面版，`desktop` profile |
| DSH 插件 | `@local/mailhub-mcp` 1.0.0，config-only bundle |
| bundle 源码 | `D:\deepseek\dsh-mailhub-mcp`，链接进 profile |
| MailHub MCP 服务 | `mailhub-mcp.exe` 0.4.1 |
| MCP 协议版本 | 2025-06-18 |
| 传输方式 | 本地 stdio |
| 工具数 | 13，模型侧前缀 `mcp__mailhub__` |
| 已验证范围 | 插件 active、工具发现、只读 `mail_accounts`、超时配置重载 |
| 未验证范围 | 发信/删除/账号/备份等写操作，长超时/断线/并发，界面图标显示 |
