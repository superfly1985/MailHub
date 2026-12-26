# MailHub — 项目说明

本机邮件客户端 + 本地 MCP 服务。Rust workspace（核心库、MCP、Tauri 壳）+ React 界面。

## 常用命令

```bash
cargo test -p mailhub-core                       # 单测 + 假 IMAP 服务器集成测试 + 本地 HTTP 接口测试
cargo test -p mailhub-mcp                        # MCP 的纯函数测试
cargo check --workspace                          # 全部编译
pnpm typecheck && pnpm build                     # 界面
pnpm tauri dev                                   # 开发模式起整个程序
pnpm tauri build                                 # 安装包（NSIS）
cargo run -p mailhub-core --example mock_servers # 本机假 IMAP(41993) + SMTP(41025)
cargo run -p mailhub-core --example provider_smoke # 不登录，验证到各家服务商的收发连接（可跟服务商 id，如 -- 163 qq）
```

## 结构

- `crates/mailhub-core`：所有邮件能力，只在这里实现一次。
  - `service/`：`Service` 是唯一入口（账号、邮件、发送、通讯录、统计、设置）。
  - `sync/worker.rs`：每个账号一个同步线程，持有一条长连接（IDLE / 轮询）。其它代码通过 `Cmd` 发命令给它，不直接碰 IMAP。
  - `mail/`：IMAP、SMTP、MIME 解析和构造、TLS。
  - `db/`：SQLite + FTS5 全文索引。
  - `http/`：本地 HTTP 接口（axum）。`router()` 是唯一路由表。
- `crates/mailhub-mcp`：stdio MCP 服务。自己不碰邮件，全部通过本机回环地址调主程序的 HTTP 接口；主程序没开就拉起来。
- `crates/mailhub-backupd`：云端备份服务端（零知识：只存密文和登录凭证哈希）。用户在客户端注册用户名+密码，客户端本地用 PBKDF2(密码, 盐) 派生 auth_key 发上来，服务器只存它的哈希当登录凭证；密码本体不出本机。只听 127.0.0.1，TLS/限流交给 nginx；管理走 SSH 子命令（`admin-stats/list/...`，**以服务用户跑**：`sudo -u mailhub-backup ...`，root 直接跑会把 DB 文件属主改坏）或 `/admin` 网页后台（管理员账号在 admins 表，`admin-passwd <用户名>` 设密码、密码从 stdin 读；会话 12 小时，连错 10 次锁 10 分钟，改密码会吊销旧会话）。邀请码开关在 config 表、后台可运行时切换（关=宽松注册，env 只定首次初始值）；「清空云端」= 清掉该用户的版本并吊销会话；管理员可下载密文快照和写档案备注，解密始终靠用户的密码。客户端实现在 `service/online.rs`。
- `src-tauri`：窗口、托盘、通知、开机自启。界面通过 `api` 命令在进程内调同一个 `router()`。
- `src`：React 界面。`lib/api.ts` 是所有接口调用的唯一出口。

## 约定

- **加接口**：`http/handlers.rs` 加函数 → `http/mod.rs` 加路由 → `src/lib/api.ts` 加方法 → 需要给 agent 用时在 `mailhub-mcp/src/tools.rs` 加工具（参数放 `args.rs`）。
- **服务商兼容问题**先查 `providers.rs` 和 `mail/imap.rs` 里已有的处理（网易的 ID 命令、节点池证书、新浪的系统 TLS），不要在调用方打补丁。改了服务商参数或收发连接代码，跑一遍 `provider_smoke`（假服务器是明文的，测不出 465 端口的 TLS 问题）。
- **MCP 的 stdout 是消息通道**，里面不能用 `println!` 调试；日志走 `log.rs` 写到数据目录的 `logs/mcp.log`。
- **密钥**：授权码只进系统凭据库（或 `MAILHUB_SECRET_FILE` 指定的文件），不进数据库、日志、对话。`runtime.json` 里的令牌不要打印。
- **测试隔离**：涉及真实进程的验证，用 `MAILHUB_DATA_DIR` 指到一个临时目录，并设 `MAILHUB_SECRET_FILE`，别碰用户真实的数据目录和凭据库。设了 `MAILHUB_DATA_DIR` 就等于锁定了存储位置（指针文件和迁移不生效，接口会拒绝改位置）。
- **存储位置**：实际数据目录由默认目录里的 `data-location.json` 指针决定；迁移在主程序启动时、开库之前做（`config::migrate_if_requested`）。改迁移逻辑别破坏"搬一半断了下次接着搬"的性质。
- **备份文件**（`.mailhubbak`）：PBKDF2 + AES-256-GCM 密码加密，包含账号、授权码、通讯录、偏好。恢复按邮箱对上现有账号。授权码只在系统凭据库和备份文件里，别往日志、数据库、对话里写。
- **云端账号**：本地两个秘密都在系统凭据库（`cloud:token` 会话令牌、`cloud:password` 加密密码）；账号状态在 settings 表 `online` 键里（不在 AppSettings，恢复备份时不能被覆盖）。密码只在登录/注册瞬间参与本地派生，别写进日志或 MCP 工具的常规输出。改密码走 `?prune=1`（先传新密文再换凭证，其它设备会话全部吊销）。服务器地址测试时通过 settings 里的 `server` 字段指向假服务器，别让单测碰真域名。旧版「恢复密钥」绑定在读取状态时自动清掉（`online:*` 秘钥删除、状态复位）。
- **云端多机同步**：上传必须带 `?base=N`（本地已消化的最新版本），服务器基线落后回 409；客户端收到 409 或发现云端有没见过的版本时，先拉云端合并进本地（账号按邮箱归并、通讯录并集）再收集快照推送——**快照必须在合并之后收集**，顺序错了会推旧内容。`last_version` 的语义是"内容已合并进本机的版本"，新设备登录时记 0 不是云端最新版（同一设备重新登录则保留进度）。并集合并意味着删除不跨设备传播（通讯录复活比丢失安全），改这个语义要先想清楚墓碑机制。
- **不要读取或打印** `C:/Users/X16 PLUS/.zcode/mail/config.json`（里面有别的工具用的授权码）。
- 界面文案用中文，不带表情符号；图标只用 `lucide-react` 里存在的名字（先查再写）。注释解释"为什么"，不解释"是什么"。
- 辅助脚本用 Rust 或 Node，不用 Python。
