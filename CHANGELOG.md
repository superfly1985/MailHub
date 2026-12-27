# Changelog

本文件记录用户可见更新，格式遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，版本号遵循 [Semantic Versioning](https://semver.org/lang/zh-CN/)。

## [0.5.6] - 2026-12-27

### Fixed

- PowerShell 示例改纯 ASCII，避免 PS 5.1 无 BOM 解析失败
- 0.5.5 测试反馈 9 项与两项需求

## [0.5.5] - 2026-12-27

### Fixed

- 卸载收尾清理凭据/注册表，用户数据默认保留并告知位置
- /docs 动态发布信息+缓存头，官方源为主的校验口径，双发门禁

## [0.5.4] - 2026-12-27

### Fixed

- clean-machine onboarding and SHA-256-only verification

## [0.5.3] - 2026-12-27

### Changed

- 常规维护与内部调整

## [0.5.2] - 2026-12-27

### Fixed

- harden onboarding install verification and release fallbacks

## [0.5.1] - 2026-12-27

### Changed

- 接入文档补全新电脑从零安装路径（第 0 步）：先确认客户端装没装，没装时 AI 助手可读 /downloads/latest.json 自动下载官方安装包静默安装；在线文档 /docs、/docs.md、接入 Skill、README 四处同步

## [0.5.0] - 2026-12-27

### Added

- 官方一键接入程序 mailhub-onboard + MCP 账号录入 mail_account_add

## [0.4.1] - 2026-12-27

### Fixed

- 新浪邮箱反复报"TLS 握手失败"：被服务器临时掐断的握手不再误判为证书错误（一次就等 30 分钟），改为指数退避几十秒自动恢复
- 补上被 .gitignore 误挡的 mail 源码模块，公开仓库源码现已完整

## [0.4.0] - 2026-12-27

### Added

- 通讯录标签：预置标签（同事/客户/供应商/家人/朋友/订阅）、行内下拉选标签、每标签固定配色、按标签筛选；AI 可通过 MCP 批量打标签
- 独立邮件组：群发收件人集合，写信时按组带入收/抄/密送，随云端备份多机同步；MCP 新增 mail_groups 工具
- 自动更新：设置 → 通用 → 检查更新，更新包带签名验证；更新源主用自家下载页、GitHub Releases 兜底
- 侧栏标题显示版本号，有新版本带红点，点击直达更新页
- MCP 全工具跑通并配完整文档；备份服务器上线免登录的 MCP 文档页和下载页（mailhub-backup.meta-qa.cn）

### Fixed

- 修掉建邮件组会卡死整个程序的死锁
- MCP 补齐 mail_contacts 打标签、mail_groups、mail_backup 等工具并实测 17/17 通过

## [0.3.0] - 2026-12-26

### Added

- 联系人支持停用——写信联想不再带出，来往统计照常
- 写信/阅读独立窗口、右键菜单增强、分栏拖拽、正文缩放、附件批量下载

## [0.2.0] - 2026-12-26

### Added

- /admin 网页管理后台
- 后台完善——重置凭证、邀请码运行时开关、档案与密文下载

## [0.1.0] - 2026-12-26

### Added

- 多账号收发：163 / 126 / yeah / QQ / Foxmail / 新浪 / 139 / 189 / 阿里云 / Gmail，以及任意 IMAP 邮箱
- 同步引擎：每个账号一条 IMAP 长连接（IDLE / 轮询），新邮件及时到达；本地 SQLite + FTS5 全文索引，中文按字命中
- 发信、草稿、附件、通讯录：通讯录自动从往来邮件收集，可与外部通讯录文件双向同步
- AI 助手接入：自带 mailhub-mcp（MCP 服务），收发、检索、统计、通讯录、在线备份都能让助手代劳；授权码始终留在本机
- 零知识在线备份：账号、授权码、通讯录、偏好加密后存到自建服务器；多台电脑共用一个备份槽位，落后自动合并收敛
- 本地备份：.mailhubbak 密码加密文件（PBKDF2 + AES-256-GCM），不依赖服务器
- 存储位置可迁移：数据目录搬家支持断点续搬；托盘常驻、系统通知、开机自启
