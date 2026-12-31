# Changelog

本项目的所有重要变更都记录在此文件。格式参考 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)；版本号遵循 [Semantic Versioning](https://semver.org/lang/zh-CN/)。条目面向最终用户，保持简洁；过程细节归档在 `docs/archive/` 或 Git 历史中。

## [0.1.0] - 未发布

### Added

- GUI 打磨（G1）：新增统一可访问确认/输入弹窗 `ConfirmHost` 替换全部 `window.confirm`/`window.prompt`（焦点陷阱、Esc/遮罩关闭、焦点恢复、`aria-modal`、危险操作默认聚焦取消、Enter 提交、`prefers-reduced-motion`/`focus-visible`）；应用商店卡片接入校验快照图标（`GET /api/v1/app-store/snapshots/{snapshot_id}/apps/{app_id}/{version}/icon`，`apps:read`、白名单 `icon.*`、无符号链接、512 KiB 上限、`nosniff`/CSP/私有缓存；前端失败回退首字母）、deprecated 徽标、按签名状态风险边框与键盘可达卡片按钮；更新 OpenAPI（162 路径）与前端生成物。
- 文件路径沙箱强化（ISSUE-011）：`rspanel-fs` 改用 Linux `openat2(RESOLVE_IN_ROOT|RESOLVE_NO_MAGICLINKS)` 解析（旧内核回退 `O_NOFOLLOW`），全部读写/上传/创建/重命名/删除/chmod 经父目录 fd 相对 `*at` 系统调用并拒绝最终符号链接；上传临时文件校验 dev/ino；递归删除与 tar.gz 解压不跟随符号链接，解压逐段防 zip-slip；新增符号链接/删除/解压安全单测。
- Job 调度与 Agent 围栏加固（ISSUE-007）：调度器按 kind 并发限额（默认 2；`app-store.sync` 1、服务操作 4 等）并避免同主机同目标并发，取代固定全局 4 并发（全局上限 8）；Agent 操作记录改为含 `job_id/host_id/method/params_hash/fencing_token/deadline` 的 0600 原子写文件，强校验参数哈希与 token 单调性（旧 token `stale_operation`、重复操作幂等重放/`operation_conflict`、路径校验），补充 Agent 与存储单测。
- 全局变更请求幂等（ISSUE-007）：新增 `Idempotency-Key` 中间件与三后端 `idempotency_keys` 迁移（0007）；同一用户 + 方法/路由/查询 + key 在 24h 内重放首次响应（`Idempotency-Replayed: true`，5xx 不缓存），相同 key 不同请求体返回 `409 idempotency_conflict`；过期键由保留清理任务删除；`toolbox_it` 覆盖重放与冲突。
- Job 页面实时更新：接入 SSE `job` 主题（`EventSource /api/v1/events?topics=job`），任务创建/进度/完成时自动刷新列表、更新选中任务状态并追加 `job.log` 日志，保留 15s 轮询兜底。
- 站点健康检查（ISSUE-014/A7）：新增 Agent `sites.health_check` 与 `GET /api/v1/sites/{id}/health`（`sites:read`），对站点域名（含 wildcard → www 探测）经本机回环 `--resolve` 探测 HTTP/HTTPS 可达性、状态码、延迟与错误，TLS 探测不校验证书链（证书管理独立）；返回总体 `ok` 与逐域名 probes；前端站点页健康检查按钮与中英文案；新增单元测试与 `sites_it` 断言。
- 审计导出加固与测试：CSV 导出对以 `= / + / - / @ / Tab / CR` 开头的字段加 `'` 防公式注入，保持引号/换行 CSV 转义；NDJSON 保留原始值；`toolbox_it` 覆盖格式过滤/limit/未认证/非法格式/导出审计记录。
- 主机工具箱（ISSUE-035）：Agent 新增 `host.toolbox.info`/`host.timezone.set`/`host.journal.vacuum`/`host.docker.prune`/`host.updates.check`；Server 新增只读工具箱/更新检查与需 `confirm=true` 的时区/日志清理/Docker 分类清理 API（host:manage + CSRF + 审计，共享 `rspanel-proto::system_contract` 校验）；支持 timedatectl 或 /etc/localtime 时区回退、journald 1-365 天 vacuum、Docker containers/images/volumes/networks prune、apt/dnf/pacman 更新检查、重启提示；前端设置页工具箱卡片；新增 host/container/proto 单测与 `toolbox_it` 集成测试、更新 smoke 校验。
- 架构收敛整理：`rspanel-server` 将原 `handlers/modules.rs` 拆分为 sites/certs、alerts、audit、settings、workloads 独立模块并删除单体文件；`rspanel-storage` 拆分 `models.rs`、17 个 `store_*.rs` 领域实现与 `tests.rs`（公开 API 不变）；前端所有路由改为 React.lazy/Suspense 懒加载并配置 Vite manualChunks（react/router/xterm 独立分包，消除 >500KiB 主 chunk 警告），移动端侧栏改为抽屉+遮罩，应用商店源信任模式/签名状态增加风险分级徽标。
- 应用商店完整化（A4/A5）：私有 Git HTTPS 应用源凭据（用户名/密码或 token 经 `secrets` 加密存储，AAD 绑定源 ID；同步通过临时 0700 askpass 脚本与受限环境注入，禁用 credential helper/终端提示，错误信息脱敏，响应/审计/日志不回显）及创建/更新/清除/删除源联动；后台 `auto_sync` 调度器按 `sync_interval_hours` 触发 `app-store.sync` Job 并防同源并发重复；旧快照与缓存清理（保留 active/awaiting_trust/被 stack 引用及最近 N 个 superseded，默认 2，DB 与目录同步清理）；前端源凭据输入/设置/清除操作与中英文案；新增调度/凭据/IT 单测与集成测试。
- 安全审查修复（ISSUE-023 首轮）：插件 UI ticket 改用常量时间 HMAC 校验；插件包落盘目录强制 0700/文件 0600 并加测试；插件 HTTP 出站 header 严格 token/控制字符/危险头校验；应用源 HTTPS 同步新增 DNS 解析私网/环回/链路本地/元数据拦截、解析 IP 固定（`http.curloptResolve`）、禁重定向、协议白名单、拒绝 userinfo 与非法 git ref；示例插件新增 WASI 文件/环境/参数/socket 拒绝探测测试；前端插件 iframe 桥校验抽取为 `parsePluginBridgeMessage` 并补充伪造/重放/超限单测；新增 `docs/security-audit.md` 审查记录，并将安装冒烟限定在 release 流水线执行。
- WASM 插件宿主 MVP（ISSUE-020）：新增 wasmtime 52 Component Model 运行时（`rspanel:plugin@1.0.0` WIT：init/handle 导出与 KV/日志/HTTP/notify/capability 导入；fuel+epoch 超时、StoreLimits 内存限制、最小默认拒绝 WASI 上下文；trap/超限自动卸载置 error 并写系统审计）；`.rspanel-plugin`（zstd+tar）打包/解包/路径与限额校验与 Ed25519 签名策略；新增插件 inspect/install/upgrade/enable/disable/reload/permissions/uninstall/rpc/UI ticket 与 `/plugin-ui` 严格 CSP/ETag 静态托管，前端插件管理页与 sandbox iframe postMessage 桥；SQL 仓储插件状态/权限/KV 与配额，HTTP 出站 SSRF 防护/IP 固定，capability 白名单代理与插件 actor 审计；`rspanel-ctl plugin pack|verify|keygen` 与 `examples/plugins/hello` 示例插件；补单测、`plugins_it` 集成测试与 Smoke 校验，文档/OpenAPI/前端生成物同步。
- 容器完整化管理：新增 `rspanel-proto::container_contract` 共享校验；Agent `containers.stats`/`containers.inspect`/`containers.remove`/`containers.images.remove`/`containers.images.prune`/`containers.networks.*`/`containers.volumes.*`/`containers.daemon_config.get/apply`/`containers.registry_login/logout`，新增 `terminal.open` 容器 exec（`docker exec -it` PTY，仅允许 sh/bash）与冲突错误映射；Server 新增容器详情/统计/删除（确认+force）、exec 会话（`containers:manage`+`terminal:use`）、镜像拉取 Job/删除/清理（确认/冲突 409）、网络/卷 CRUD（删除确认、内置/使用中保护）、Docker daemon.json 受控配置（仅镜像加速与 json-file 日志轮转/live-restore，读取脱敏，备份/保留权限/重启/失败回滚）与 registry 登录/退出（stdin 密码、不落审计/日志）；前端容器页扩展 stats/详情/exec/删除、镜像拉取删除清理、网络/卷、daemon 配置与 registry 凭据中英文界面；补充 `rspanel-container`/`rspanel-terminal`/`container_contract` 单测与 `containers_it` 集成测试、Smoke 校验，并同步文档/OpenAPI。
- 数据库管理闭环：新增 `databases.install` Job（MariaDB/PostgreSQL/Redis 按 apt/dnf/pacman 安装、systemd 启动、管理员初始化与端口就绪等待，失败标记 `error`）、已有实例纳管（`databases.test_auth` 验证凭据）、实例启停/重启、数据库/用户/授权回收/密码重置（MySQL/PostgreSQL 白名单 SQL，临时 0600 配置/stdin/`PGPASSWORD`）、Redis 内置 RESP 客户端连通性/信息/DBSIZE/密码修改（CONFIG SET+REWRITE）、凭据加密与审计 `reveal-credential`（`secrets:reveal`、no-store）、`database_accounts` 三后端迁移 `0006_database_accounts.sql`、前端数据库管理页面（安装/纳管/实例/数据库/用户/授权/揭示与测试）、`rspanel-database` 单测与 `databases_it` 集成测试。
- CI 安装包冒烟：新增 `scripts/smoke.sh` 并在 `develop`/`RC`/`master`/Release 的构建矩阵中启用 `run_smoke`（安装 `.deb` 后通过真实 HTTP API 与 Agent UDS 验证认证初始化、健康/就绪、宿主/容器/应用源/栈基础接口、本地 Git 应用源同步与目录、应用安装 secret 不泄漏、卸载、自定义 Compose 校验与生命周期、ACME 请求校验与 `sites.cert_issue` RPC、审计动作）；`develop` CI 改为同时构建 deb；更新 `docs/ci.md`/`docs/development.md`。
- ACME HTTP-01 证书签发与续期：新增镜像/客户端 `rspanel-sites::acme`（`openssl` P-256 账户密钥持久化 0600、ES256 JWS、ACME 目录/账户/订单/授权/HTTP-01 挑战/CSR/finalize/证书链拉取、`curl` HTTPS-only 无重定向、挑战文件写入受管 `/var/www/rspanel-acme` 并在成功/失败后清理、证书/密钥校验后 0600/0644 落盘）；Agent `sites.cert_issue`、Server `sites.cert_issue` Job 与 `POST /api/v1/certificates/acme`/`POST /api/v1/certificates/{id}/renew`（请求校验、默认 Let's Encrypt 生产目录/可配 staging、绑定站点自动 SSL 重新 apply、失败保留旧元数据或标记 error）；Server 后台自动续期调度器（到期前 30 天/可配置、去重、续期后重新应用站点、`certificates.auto_renew` 审计）；站点配置始终包含 ACME 挑战路径；证书页面增加 ACME 申请表单/绑定站点/手动续期/Job 状态；打包脚本安装 `openssl`/`curl` 依赖并创建 ACME 目录；mock ACME 单元测试与服务端集成测试覆盖签发、密钥复用、挑战清理、失败、站点绑定、手动续期与自动续期。
- Compose Stack 与应用安装闭环：新增共享 `rspanel-stack`（变量 schema/受限模板渲染/Compose 安全校验，server 与 Agent 共用）；Agent `[stacks] root`（默认 `/opt/rspanel/stacks`）受管目录与 `containers.stacks.list/status/apply/up/down/restart/remove/logs`（备份/原子写入/`docker compose config`/pull/up/失败恢复旧版本/漂移哈希）；Server `app-stacks` API 与 `app-stack.apply/action` Job（自定义 Compose 部署、应用安装/升级/失败回滚/卸载，secret 加密存 `secrets` 且仅以 `${RSPANEL_SECRET_*}` 注入 `.env` 0600，不进入 Job 参数/日志；升级同源更高版本、复用旧变量/secret、新必填变量校验）；前端应用安装/升级/Stack 操作/日志/卸载页面与日志中心 Compose 栈日志 Tab；新增 `schema_migrations` 版本化迁移（旧库自动基线 0001–0004）与 `0005_app_stacks.sql`（`app_stacks` 扩展、`app_stack_variables`）。
- 应用商店多源同步：新增官方源种子（固定 Ed25519 指纹）与自定义 Git HTTPS 源管理、`app-store.sync` Job（受限 Git 拉取、固定 commit 快照、索引/文件 SHA-256、签名/TOFU 待信任/显式未签名模式、失败保留旧快照）、源缓存与三后端迁移；应用目录/详情 API、源管理/同步/信任确认与目录浏览页面。
- 站点生命周期与证书管理：站点 PATCH/reapply、版本登记与配置备份、漂移检测、回滚、受控 Nginx 选项与 TLS 渲染（证书路径/HTTPS 跳转/ACME 挑战路径）；证书上传（PEM 校验、证书/私钥匹配、SAN/有效期/指纹解析）、受管 0600 私钥存储、列表/改名/自动续期/删除、站点证书域名覆盖校验与引用保护；站点与证书管理页面。
- 终端与文件闭环：终端 shell/cwd 白名单与环境清理、每用户并发上限、Server/Agent 双端空闲与最大时长超时（带退出原因）、WebSocket Origin 同源校验、64KiB 输入帧上限、会话 `stream_id` 修正与失效回收；文件分块流式上传（Agent upload 会话、ETag 冲突、超限/取消清理）、流式下载（Range/206/ETag/304/416）、`/files/archive` 与 `/files/extract` API 及前端压缩/解压按钮。
- 日志中心增强：新增 SSE 实时日志流（面板日志按 inode+offset 增量读取并处理轮转，服务/站点/容器增量去重推送；前端 Tab 内实时追加）、`logs.panel.follow`/`logs.site.prune` Agent RPC、`site_logs` 清理联动、`access_events` 最近 7 天总量/失败/类型/每日统计 API 与柱状图。
- 安全中心闭环：UFW/firewalld 统一规则模型与快照/apply/启停回滚；SSH 白名单配置写入受管片段并通过 `sshd -t`，待确认事务持久化、默认 60 秒确认窗口与 Agent 本地定时器自动回滚（重启恢复、reload 失败立即恢复、一次性 token 哈希校验）；fail2ban 状态/jail 白名单配置/解封与组件 Job 安装；7 项安全基线检查与修复建议；安全接口权限、成功/失败审计、SSE 安全事件与前端安全中心页面。
- 告警评估与通知完整闭环：后台评估器支持指标阈值/事件计数/证书到期/Agent 离线四类规则、持续窗口、含主机的指纹去重、冷却与恢复通知、确认静默、手动关闭后恢复前抑制；SMTP 与 Webhook 通道（加密凭据、HMAC-SHA256 签名、SSRF/DNS 固定/禁止重定向/自定义头白名单、最多 5 次指数退避并记录投递）、通道测试发送、事件筛选/详情/投递/确认/关闭 API 与页面；SSE 新增 `alerts` 事件与 `security` 登录/SSH 事件。
- 初始化 **RsPanel** 文档基线：产品需求、用例、架构、详细设计、模块设计（14 个模块）、协议、数据模型、安全模型、性能、术语、开发/测试/CI/发布/部署/UI 规范与路线图。
- 新增多机扩展设计（`docs/multi-host.md`、ADR-0013）：出站 mTLS Agent Gateway、主机身份/注册/证书生命周期、`host_id` 全链路数据/API/Job/审计/告警/插件上下文、主机范围权限、Job 操作围栏与重连对账、SSH 回滚事务持久化、能力版本协商与滚动升级。
- 建立 13 条架构决策记录（ADR-0001 至 ADR-0013）及模板/索引。
- 初始化中英文 README、中英用户手册（安装、快速上手、配置、权限、排障）、MIT 许可证、变更记录与配置模板（`config/*.example`）。
- 建立公开仓库治理与协作文件：`CONTRIBUTING.md`、`GOVERNANCE.md`、`SUPPORT.md`、`SECURITY.md`、`CODE_OF_CONDUCT.md`、Issue/PR 模板与 `.opencode/skills/rspanel-workflow/SKILL.md` 工作区 skill。
- 建立三分支（`develop` → `RC` → `master`）与 CI 流水线（品质检查、多架构 Linux 打包、master gate、tag 发布、周度安全扫描、Dependabot、分支/标签 rulesets）及本地校验脚本（文档链接/锚点、版本一致性、变更日志提取、发布产物检查）。
- 实现 Rust workspace 全部 19 个 crate 与 React/TypeScript/Vite 前端工程（中英切换、浅/深色主题、全部导航页面）。
- 实现 `rspanel-server`：认证初始化/登录/会话/CSRF/RBAC/用户与角色、主机概览与指标、进程与 systemd 服务、Job 与日志、SSE 事件、文件管理、Web 终端 WebSocket 桥接、站点配置同步、数据库能力探测与连通性测试、容器/镜像、应用目录预览、安全概览、审计、告警规则/通道存储、插件列表/UI ticket、系统设置与内嵌 SPA/OpenAPI。
- 实现 `rspanel-agent`：本地 UDS JSON-RPC 服务、宿主能力分发（`host.*`/`files.*`/`terminal.*`/`pkg.*`/`sites.*`/`databases.*`/`containers.*`/`security.*`/`operations.*`）、指标采样历史、终端 UDS 流式帧与操作记录。
- 实现 `rspanel-ctl`：`setup-token`、`reset-admin`、`export-openapi`、`doctor`、`version`。
- 实现告警规则评估辅助库、插件 manifest/权限/签名策略/UI ticket HMAC 库与 5 段 cron 解析基础库。
- 实现 deb/rpm/pacman 打包脚本、systemd 单元、sysusers、tmpfiles 与 `/etc/rspanel` 默认配置模板，并在本机 Debian 12 arm64 完成 `.deb` 安装与 systemd 启动验证。
- 生成 `docs/api/openapi.json` 与前端 API 生成物；同步已实现功能清单、路线图状态与打包说明。
- 新增可选组件引导安装：面板不再强制要求 Docker/Nginx，缺少依赖时在站点/容器/应用页面提示并可通过受控 Job 安装启用（发行版包管理器映射、健康校验、Docker 默认日志轮转配置且不覆盖已有 daemon.json）；`pkg.install` 任意包安装仍保持禁用。
- 新增日志中心（`/logs`）与固定磁盘日志归档：面板 server/agent/ctl JSON 日志按大小/日期轮转并 gzip 压缩归档，支持面板日志、systemd 服务日志、站点固定路径日志、容器日志查询与归档下载；新增 `logs:read`/`logs:manage` 权限与审计。
- 新增 SQL 设备/登录监视表 `access_events`：记录面板登录/登出/初始化/登录失败与 SSH 认证成功/失败事件（Agent 解析 journald、Server 批量去重写入），默认保留 90 天；后台任务分批清理审计/任务/连接事件等少量 SQL 日志，原始系统/站点/容器日志只落固定磁盘不进 SQL。
- 受管站点写入独立访问/错误日志路径并由 Agent 维护 logrotate；`rspanel-ctl` 写入 ctl 日志与操作审计（不记录明文凭据）。
- 完善任务中心与实时事件：新增持久化 Job 调度器（队列领取/并发限制/状态机）、Job 取消 API（`POST /api/v1/jobs/{id}/cancel`）、启动后 `reconciling` 恢复与 Agent `operations.status` 对账、Job SSE 事件（created/started/progress/log/finished）；SSE `/api/v1/events` 支持主题权限过滤、`host_id` 过滤、`Last-Event-ID` 重放与 `stream.overflow` 通知。
- 新增审计日志导出 API `POST /api/v1/audit-logs/export`（CSV/NDJSON，支持 host/action/actor/result/时间/limit 过滤与大小上限），导出动作写审计；前端审计页增加导出按钮、任务中心增加取消按钮。
- 面板设置与运维：新增运维信息 API/页面、`POST /api/v1/system/backup/export`（SQLite `VACUUM INTO` 一致性快照 + 配置 + manifest 的 tar.gz，排除 `master.key`）、`rspanel-ctl restore-backup`（校验归档、备份当前 DB 后恢复，仅 SQLite）、升级信息与指引 API；设置页增加备份下载与升级步骤展示。
- 新增安全入口路径设置：管理员可配置入口前缀（4-64 位字母数字/_/-，留空关闭），启用后仅健康检查与静态资源免前缀访问，其余必须携带入口路径；SPA runtime base、API/WS/下载链接与路由自动适配，入口根自动重定向。
- 认证与账户安全增强：个人资料编辑、密码修改（撤销其他会话）、会话列表/撤销/全部退出；登录 IP+用户名限速与账户 5 次失败锁定 15 分钟；API Token 创建（一次性明文，默认只读 scopes，可指定创建者权限子集）/列出/撤销与 Bearer 认证（无需 CSRF，权限取交集），审计记录 `actor_type=api_token`；个人资料页增加对应管理界面。
- 新增 TOTP 双因素认证：设置（密码确认 + 加密存储密钥 + otpauth URL）、启用（6 位码校验 + 一次性恢复码）、关闭（密码 + TOTP/恢复码）；登录支持 TOTP ±1 时间窗口、防重放与恢复码一次性消耗；错误/缺失计入限速与审计；个人资料页增加 TOTP 管理界面。
- 主机指标持久化：后台采集任务每 5 秒写入 `metric_rollups`（1m/5m 桶，CPU/内存/负载/磁盘），支持 from/to/metric/step 降采样查询与保留清理；SSE `host.metrics` 实时快照；仪表盘新增最近 1 小时 SVG 历史曲线，无可持久数据时回退 Agent 短时历史。
- 日志中心与连接监视增强：新增当前活跃 SSH 会话列表（解析 `who -u`）、SSH 断开事件（`ssh_logout`）采集入库；日志中心增加 3 秒跟随刷新、当前日志下载与 SSH 会话展示；新增 access-events 筛选/SQL 清理集成测试。

### Changed

- 前端构建/测试依赖安全升级：`vite` 5→6.4.6、`vitest` 2→5.1.2、`@vitejs/plugin-react` 4.7、`react-router-dom` 6→7.18.8，`pnpm audit --audit-level high` 无高危/严重告警；`web/package.json` 增加 `packageManager: pnpm@9.15.4` 供 GitHub Actions `pnpm/action-setup` 使用。
- 对外项目名称统一为 **RsPanel**；技术标识符（`rspanel-*`、`/etc/rspanel`、`rspanel.dev` 等）保持小写技术命名。
- 统一文件能力命名空间为 `files.*`、API 应用路径为 `/app-stacks` 与 `/app-store/*`、指标名 `cpu.usage_pct`、插件能力格式 `capability:<id>@<scope>`、插件 UI 路由 `/plugin-ui/<plugin_id>/<version>/...`（短期 ticket，无 Cookie 依赖）。
- 安装包默认启用并启动 `rspanel-agent`/`rspanel-server`；`/run/rspanel` 由 tmpfiles 创建为 `0750 root:rspanel`；`agent.toml` 为 `root:root 0600`、`server.toml` 为 `root:rspanel 0640`（含密码时 0600）。
- `/readyz` 仅表示控制面就绪；单个主机离线返回带 `host_id` 的 `host_offline`/`agent_unavailable`，不影响其他主机操作。
