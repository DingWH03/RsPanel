# Changelog

本项目的所有重要变更都记录在此文件。格式参考 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)；版本号遵循 [Semantic Versioning](https://semver.org/lang/zh-CN/)。条目面向最终用户，过程与测试证据归档在 `docs/archive/` 或 Git 历史中。

## [0.1.1] - 2026-12-31

### Fixed

- 修复首次打开面板登录或初始化页面时，前端在尚无会话 Cookie 时先请求 CSRF 接口导致显示 `unauthorized: missing session cookie`、无法登录/初始化的问题；登录与初始化请求不再预取 CSRF token。

## [0.1.0] - 2026-12-31

首个公开版本，提供单机（`local`）Linux 服务器运维闭环。

### Added

- **主机监控与服务管理**：实时 CPU/内存/交换/磁盘/网络/负载、历史指标降采样与图表、进程列表与受控结束、systemd 服务启停/重载/日志、主机健康与指标 SSE。
- **Web 终端与文件管理**：PTY WebSocket 终端（shell/cwd 白名单、并发/空闲/最大时长限制、容器 exec）、文件浏览与编辑、原子写与 ETag 冲突保护、分块上传、Range 下载、归档/解压、主机工具箱（时区、journald 清理、Docker 分类清理、系统更新检查）。
- **站点与证书**：Nginx/OpenResty 站点创建/修改/应用/版本备份/回滚/漂移检测、HTTP→HTTPS 与 ACME 挑战路径渲染、站点健康探测、证书上传/匹配校验/自动续期、ACME HTTP-01 签发与自动续期。
- **数据库管理**：MySQL/MariaDB、PostgreSQL、Redis 安装与已有实例纳管、数据库/用户/授权/密码管理、加密凭据与揭示审计、连通性测试。
- **容器、应用商店与 Compose**：Docker 探测与受控安装引导、容器/镜像/网络/卷管理、日志与 exec、Docker daemon 受控配置与 registry 凭据；Git 应用源同步、签名/TOFU 信任、私有源凭据、自动同步与快照清理；Compose Stack 部署/升级/回滚/卸载与变量/密钥管理。
- **安全与连接监视**：UFW/firewalld 规则与回滚、SSH 加固确认窗口与自动恢复、fail2ban 管理、安全基线检查、登录/SSH 连接事件与安全中心。
- **用户与访问控制**：初始化 token、Argon2id 密码、会话/CSRF、内置与自定义角色、API Token（受限权限与只读默认）、TOTP 与恢复码、登录限速与账户锁定、个人资料与会话管理。
- **任务中心与审计告警**：持久化 Job 队列、按类型并发限额、取消/恢复对账、Agent 操作围栏与幂等重放、全局 `Idempotency-Key`；审计查询与 CSV/NDJSON 导出、保留清理；日志中心、告警规则评估与 SMTP/Webhook 通知。
- **WASM 插件**：Component Model 沙箱、权限/主机范围授权、KV/日志/通知/HTTP/能力代理、签名与升级、隔离 UI iframe、CLI 打包/检视/签名与示例插件。
- **部署与运维**：deb/rpm/pacman 包、systemd 单元、独立 `rspanel` 服务用户、配置模板、面板备份/恢复与诊断命令；全中文/English 界面、浅色/深色主题与可访问弹窗。

### Changed

- 采用非特权 `rspanel-server` + 受控 `rspanel-agent` 双进程与 Unix Socket 通信模型；默认仅监听 `127.0.0.1:7080`。
- 文件操作使用 Linux `openat2` 路径沙箱与不跟随最终符号链接策略；危险操作统一使用可访问确认/输入弹窗。
- 应用商店卡片展示校验图标、弃用标记与签名风险分级；页面按路由懒加载。

### Fixed

- 数据库首次迁移在 SQLite/PostgreSQL 中使用单事务原子提交并登记版本，避免启动过程被中断后留下半迁移结构导致后续启动失败。

### Security

- 完成首轮安全审查修复：插件 UI ticket 常量时间校验、插件包与缓存权限、出站 HTTP 头校验、应用源 HTTPS 解析固定与私网/重定向拦截、CSV 导出公式注入防护。
- 凭据与密钥仅加密存储，不在 API、审计或日志中回显；敏感读取与变更操作执行权限校验并写审计。

### 已知限制

- v0.1 仅管理本机单主机（`local`）与单 server 实例；多机 Agent Gateway 计划于 v0.2/v0.3。
- 暂不提供计划任务与内置定时备份、DNS-01 证书、PHP 运行环境、WAF 或 SSH 公钥管理。
- PostgreSQL/MySQL 可作为元数据库，但不支持与 SQLite 之间自动迁移数据。
- 真实公共 ACME 域名签发依赖外部 DNS/HTTP 可达性，发布流水线使用本地/mock 验证；生产使用前请在自有域名上验收。
- 校验和文件随发布产物提供；GPG 签名在未配置签名密钥时暂不提供。
