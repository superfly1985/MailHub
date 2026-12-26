# Changelog

本文件记录用户可见更新，格式遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，版本号遵循 [Semantic Versioning](https://semver.org/lang/zh-CN/)。

## [0.1.0] - 2026-12-26

### Added

- 多账号收发：163 / 126 / yeah / QQ / Foxmail / 新浪 / 139 / 189 / 阿里云 / Gmail，以及任意 IMAP 邮箱
- 同步引擎：每个账号一条 IMAP 长连接（IDLE / 轮询），新邮件及时到达；本地 SQLite + FTS5 全文索引，中文按字命中
- 发信、草稿、附件、通讯录：通讯录自动从往来邮件收集，可与外部通讯录文件双向同步
- AI 助手接入：自带 mailhub-mcp（MCP 服务），收发、检索、统计、通讯录、在线备份都能让助手代劳；授权码始终留在本机
- 零知识在线备份：账号、授权码、通讯录、偏好加密后存到自建服务器；多台电脑共用一个备份槽位，落后自动合并收敛
- 本地备份：.mailhubbak 密码加密文件（PBKDF2 + AES-256-GCM），不依赖服务器
- 存储位置可迁移：数据目录搬家支持断点续搬；托盘常驻、系统通知、开机自启

