# 路线图与活跃任务

本文是 RsPanel **唯一活跃计划入口**：记录未完成的里程碑、功能范围、工程任务与缺陷。已完成并通过验收的能力移入 [features.md](features.md) 并从此处移除；历史过程摘要归档到 `docs/archive/`（首次归档时创建）。

- 编号规则：新增任务使用下一个 `ISSUE-NNN`，历史编号不复用。
- 状态：`todo` / `in-progress` / `blocked` / `review`（验收中）。
- 优先级：`P0`（安全/基础阻塞）、`P1`（v0.1 必需）、`P2`（增强/后续）。
- 当前基线：v0.1.0 已发布（2026-12-31）；当前开发版本为 **v0.1.1（未发布，0.1 修订版）**，待维护者决定发布时间。单机 Linux 功能、统一日志/归档/日志中心、SQL `access_events`、系统工具箱、跨发行版/架构打包与 release Actions E2E 已完成；后续 v0.2/v0.3（多机、计划任务与备份等）见下文。已实现能力清单见 [features.md](features.md)，v0.1.0 验收与性能记录见 [archive/](archive/README.md)。

## 1. 里程碑

| 里程碑 | 目标 | 状态 |
|--------|------|------|
| M0 文档基线 | 产品/架构/详细设计/模块/协议/数据模型/安全/ADR/路线/用户文档基线，仓库初始化 | 已完成 |
| M1 基础骨架 | Cargo workspace、核心契约、三后端存储与迁移、server/agent UDS 握手、认证/RBAC/setup、审计基础设施、前端壳与 OpenAPI 生成、CI 门禁 | 已完成（v0.1.0；TOTP/API Token/限流/Job 取消与恢复均已实现） |
| M2 主机与终端/文件 | 主机监控与历史、进程/systemd 服务、Web 终端（PTY+WS）、文件管理/上传下载/归档、前端页面 | 已完成（v0.1.0；指标持久化/SSE/历史曲线、流式大文件、终端超时与 openat2 沙箱均已实现） |
| M3 容器与应用商店 | Docker 管理、Compose stack、应用模板与目录、内置模板、前端页面 | 已完成（v0.1.0；容器/镜像/网络/卷/exec/daemon 配置/registry、Compose/Stack、多源应用商店、私有源凭据与自动同步已实现） |
| M4 网站/数据库/安全 | Nginx/OpenResty 站点与 ACME、数据库引擎管理、防火墙/SSH 加固/fail2ban/基线、前端页面 | 已完成（v0.1.0；站点生命周期/健康检查、ACME、数据库安装纳管、防火墙/SSH 确认回滚/fail2ban/基线均已实现） |
| M5 告警/插件/打包 | 告警规则与 SMTP/Webhook、审计导出/保留、WASM 插件宿主 MVP、deb/rpm/pacman 与 systemd 打包、release 草稿流程 | 已完成（v0.1.0；告警、审计导出、插件宿主/CLI/示例、三格式打包与 release 工作流已实现；跨发行版/架构 E2E 由 release.yml distro-e2e 执行） |
| N1 当前迭代（v0.1 功能补齐一） | Job 调度器收尾、审计导出、面板设置与运维、系统工具箱 | review（ISSUE-033/019/034 已实现；ISSUE-007 并发策略/幂等键/Agent fencing 已实现并含 UT，待验收；ISSUE-035 系统工具箱已实现待验收） |
| N2 安全与可观测性增强 | 认证安全收尾、日志/连接监视增强、指标历史、告警评估通知、防火墙/SSH/fail2ban | review（N2-1 认证安全、N2-2 日志/连接监视增强、N2-3 指标历史、N2-4 告警评估通知、N2-5 防火墙/SSH/fail2ban 均已实现待验收；Compose Stack 日志随 N3-4 补齐） |
| N3 业务模块完整化 | 终端/文件收尾、站点与 ACME 证书、数据库纳管、容器资源与 Compose/应用商店 | review（站点/ACME、数据库、容器完整化、Compose/应用商店均已实现待验收；剩余真实环境 E2E 归入 ISSUE-024） |
| N4 插件、发布与硬化 | WASM 插件宿主、跨发行版/架构打包矩阵、发布工具链、安全审查/E2E/性能/发布 | in-progress（ISSUE-020 WASM 插件宿主 MVP 已实现待验收；其余打包矩阵/发布工具链/安全审查/E2E） |
| M6 v0.1 硬化与发布 | 安全审查、跨发行版/架构矩阵验证、性能基准、文档收口、CHANGELOG/发布 | 已完成（v0.1.0，2026-12-31） |
| M7 多机基础（v0.2） | 出站 mTLS Agent Gateway、主机注册/审批/证书生命周期、`host_id` 全链路与远程传输、Job 围栏对账、Agent-only 包与滚动升级、多机前端主机选择器 | todo |
| M8 多机运营（v0.3） | 主机组与批量操作、主机范围 RBAC/Token/插件授权、多机监控聚合与告警主机选择器、容量/安全硬化 | todo |

依赖关系：M1 →（M2、M3、M4 可部分并行）→ M5 → N1 → N2 → N3 → N4 → M6 → M7 → M8。N1 聚焦日志/运营基础（已完成日志/归档），N2 补齐安全/可观测性基础，N3 补齐业务模块闭环，N4 完成插件/打包/安全硬化与发布；M5 插件/打包可与 N2/N3 并行准备。多机 M7/M8 在 v0.1 稳定后启动（与 v0.2 计划任务/备份等可并行，详见 [multi-host.md](multi-host.md) §1）。


### 1.1 参照成熟产品的功能分解总览

> 约定：大功能参照成熟服务器运维面板的常见功能域，每个大功能拆成可独立验收的小特性；已实现项在 [features.md](features.md) 逐项列出，未实现项按下方任务编号在 N1–N4 迭代中逐项实现并验收。

| 大功能（参照成熟产品） | 已实现小特性 | 未实现小特性 → 任务 / 迭代 |
|----------------------|--------------|------------------------------|
| 面板总览与主机监控 | 仪表盘静态信息、`/proc` 实时指标、短时内存历史、服务器 1m/5m 指标持久化/降采样/保留、`host.metrics` SSE、SVG 历史曲线、主机/健康 API、进程列表/结束确认、systemd 服务操作/日志 | 进程/服务分页与注入测试/基准收尾 → ISSUE-009；开销/准确度基准记录见 ISSUE-025 |
| 终端与文件 | PTY+UDS 帧+WS 桥接、xterm.js 页面、shell/cwd 白名单、并发上限、双端空闲/最大时长超时、WS Origin 校验、帧上限、流式分块上传/下载（Range/ETag/304/416）、原子写、归档/解压 API+UI、openat2 路径沙箱 | 跨发行版终端 E2E → ISSUE-010/011 收尾（N3-1，review）；SSH/SFTP 远程文件不在 v0.1 |
| 网站与反向代理/证书 | Nginx/OpenResty 探测/安装引导、站点 CRUD/PATCH/reapply、版本备份/回滚、漂移检测、受控选项、TLS/ACME 路径渲染、固定日志路径、证书上传解析/存储/绑定/删除保护、站点与证书页面 | 健康检查探测细化；ACME HTTP-01 账户/签发/续期/到期告警 → ISSUE-015 剩余（N3-2）；DNS-01/证书导出/WAF/重定向/缓存等 → v0.2+ |
| 数据库 | 引擎能力探测、TCP 连通性测试；安装 Job/纳管/启停/数据库/用户/授权/回收/重置密码/凭据加密与揭示审计/前端页面；Redis 信息/密码修改；`database_accounts` 迁移 0006 | 真实三发行版/三引擎适配验收记录 → ISSUE-024；备份恢复/phpMyAdmin/pgAdmin/慢查询/远程纳管/Redis ACL → v0.2+ |
| 容器与镜像 | Docker 探测/安装引导/默认日志轮转、容器列表/启停重启/详情/统计/删除/exec、日志查询、镜像列表/拉取 Job/删除/清理、网络/卷 CRUD、Docker daemon.json 受控配置（镜像加速/日志轮转/live-restore，备份重启回滚）、registry 登录/退出、容器页面完整管理 | Podman 适配、容器创建表单、日志实时流 → v0.2+；真实 Docker 宿主端到端验收 → ISSUE-024 |
| 应用商店与 Compose | 独立仓库格式/多源/签名（ADR-0014）、官方源/自定义源同步与目录、私有源凭据、auto_sync 调度与旧快照清理；Compose Stack 受管目录与 apply/up/down/restart/remove/logs、漂移检测、共享 `rspanel-stack` 校验/渲染；应用变量/secret 加密存储、安装/升级/回滚/卸载、前端页面与日志中心 Tab | 真实 Docker 宿主端到端验收 → ISSUE-024；插件生态/更多仓库能力 → v0.2+ |
| 安全与防火墙 | 防火墙/SSH/fail2ban 只读状态、安全基线检查、页面；登录/SSH 事件监视；UFW/firewalld 统一规则/快照/apply/启停回滚；SSH 白名单片段+确认窗口持久化自动回滚；fail2ban 受管 jail/解封/组件安装；7 项基线与修复建议；安全审计与 SSE | SSH 公钥/基线自动修复/系统更新/SELinux/nftables 独立后端 → v0.2+；ISSUE-017 进入 review |
| 用户/认证/RBAC | setup token、登录/登出/会话/CSRF、Argon2id、内置/自定义角色、用户 CRUD/禁用/重置密码、`reset-admin`、日志权限、登录事件、API Token（默认只读/撤销/Bearer）、登录限速/账户锁定、密码修改/个人资料、会话列表/撤销/全部退出、TOTP+恢复码（加密存储/防重放/一次性） | OIDC/Passkey/细粒度 ACL/登录通知/密码过期策略 → v0.3+；ISSUE-005 进入 review |
| 审计、日志中心与连接监视 | 审计查询/页面、审计 CSV/NDJSON 导出、SQL 保留清理、固定路径面板 JSON 日志、20MiB/每日轮转+gzip 归档、日志中心（面板/服务/站点/容器/登录与连接）、归档下载/清理、`access_events` 面板/SSH 登录/失败/断开事件、当前 SSH 活跃会话、ctl 日志与审计、SSE 实时跟随、站点日志清理联动、7 天失败统计图 | Compose Stack 日志 → N3-4（ISSUE-013）；审计哈希链/转发/Prometheus → v0.3+；ISSUE-036 进入 review |
| 告警与通知 | 规则/通道 CRUD+校验、加密通道凭据与测试发送、后台四类规则评估（持续窗口/冷却/恢复/确认静默/手动关闭抑制）、去重指纹含主机、Webhook HMAC/SSRF/DNS 固定/重试、SMTP、投递记录、SSE alerts/security 主题、告警页面（筛选/详情/投递/确认/关闭/SSE 刷新） | 更多通道/静默/维护窗口/分组 → v0.2+；ISSUE-018 进入 review |
| 插件系统 | manifest/权限/包与 Ed25519 签名校验、wasmtime Component 运行时（fuel/epoch/内存/WASI 默认拒绝）、KV/http/notify/capability host ABI 与缓存/代理/审计、安装/检视/升级/启停/重载/权限/卸载、UI ticket + 严格 CSP 静态托管、前端沙箱 iframe postMessage 桥、`rspanel-ctl plugin` 与示例插件 | 插件 SDK 完整工具链/公共与私有仓库、`on-event` 事件订阅、独立进程宿主、KV HTTP 管理 API → v0.2+；真实发行版 E2E → ISSUE-024 |
| 任务中心与实时事件 | 持久化 Job 调度器、队列领取/并发限制、取消 API、启动恢复 reconciling+对账、Job 日志/页面、job SSE 事件、SSE 主题/主机过滤+Last-Event-ID 重放+overflow | ✅ 每类任务并发限额/同目标串行（`claim_next_job_with_policy`）、全局 `Idempotency-Key`、Agent 操作日志 fencing/幂等重放/旧 token 拒绝（均已实现并含 UT） → ISSUE-007 review（N1） |
| 系统设置与运维 | 站点名/语言/保留策略/安全入口设置、系统信息、组件状态/安装 API/页面、`doctor`/OpenAPI/版本/个人资料、运维信息、面板备份导出/恢复 CLI、升级指引 | 时区/系统信息/磁盘、journald vacuum/Docker prune/更新检查与重启提示已实现 → ISSUE-035（review）；内置 TLS/绑定域名动态修改列为后续增强（当前由 `server.toml` + 反向代理配置） |
| 打包、安装与升级 | deb/rpm/pacman 脚本、systemd/sysusers/tmpfiles、配置模板、日志目录、本机 Debian arm64 `.deb` 安装/升级与接口验收 | x86_64/arm64 打包矩阵、rpm/pacman 安装/升级/卸载冒烟、Agent-only 包 → ISSUE-021（N4-2）；校验和/签名/发布草稿/诊断 → ISSUE-022（N4-2）；安全审查/E2E 矩阵/性能/文档发布 → ISSUE-023–026（N4-3/4） |
| 计划任务与备份（v0.2） | 5 段 cron 解析基础库（无用户页面） | Cron 调度器、备份策略/本地/S3/WebDAV、恢复/保留、面板定期备份 → [scheduler-backup.md](modules/scheduler-backup.md) / v0.2；面板最小备份导出由 ISSUE-034 先覆盖 |
| 多机管理（v0.2/v0.3） | 无（单机 `local`） | Agent Gateway mTLS/PKI/主机注册审批、`host_id` 全链路、远程 Job 围栏对账/滚动升级、多机前端主机选择器 → ISSUE-027–030（M7）；主机组/批量/主机范围 RBAC/容量安全 → ISSUE-031–032（M8） |



### 1.2 自主创新与差异化候选（超越成熟产品常见能力）

以下为不局限于成熟产品既有功能的自主规划方向，均可按现有安全/权限/Job/审计模型实现；未排期前保持 `todo`，实现并验收后移入 [features.md](features.md)。

| ID | 想法 | 价值/差异化 | 优先级 | 状态 | 模块 | 初步验收方向 |
|----|------|------------|--------|------|------|--------------|
| ISSUE-037 | 变更预演（Plan/Diff）与自动快照时间线 | 所有配置/宿主写操作先产出可读 diff、风险提示与预计影响，确认后 Apply 并自动生成回滚快照；按资源展示可回滚时间线 | P2 | todo | core/server/agent/frontend | `sites/databases/containers/security/settings` 写操作统一 plan→apply→snapshot；时间线可回滚并写审计 |
| ISSUE-038 | 声明式基础设施（GitOps 导出/导入与漂移修复） | 将站点、反代、容器栈、告警规则、角色（不含密钥明文）导出为声明式 YAML/JSON，可存 Git 或本地仓库；支持离线 plan/apply、导入前校验与漂移修复 | P2 | todo | server/agent/frontend | 导出/导入/校验/漂移检测/幂等 apply 测试；密钥以引用/环境注入，不写入导出文件 |
| ISSUE-039 | 受控自愈 Runbook（白名单自动化动作） | 针对磁盘满、服务异常、容器退出、证书临期等事件配置白名单修复动作（重启、清理归档/日志、扩容提示、Docker prune 等），带审批/冷却/失败回滚，禁止任意脚本 | P2 | todo | alerts/server/agent | 触发条件、白名单动作、冷却/审批/回滚/审计；禁止命令注入与任意 shell；演练模式先跑 dry-run |
| ISSUE-040 | 一键脱敏诊断包、离线救援令牌与离线组件包 | 汇总脱敏后的日志摘要/配置/能力探测/失败 Job 生成诊断包；提供本机离线紧急恢复流程与离线组件（nginx/docker 等）缓存，适配内网/离线小主机 | P2 | todo | ctl/server/agent | 诊断包脱敏校验与大小上限；离线组件安装/回滚；紧急恢复无需外网且需本机 root 确认 |
| ISSUE-041 | 高风险操作双人复核（Four-eyes 审批流） | SSH/防火墙修改、删除资源、凭据揭示、升级等高风险操作可开启申请→复核→执行→留痕；轻量实现不引入外部 IAM | P2 | todo | users-rbac/server/frontend | 申请/批准/拒绝/过期状态机，申请人不能自批；审批和执行分别审计；无审批人时回退策略明确 |
| ISSUE-042 | 小主机资源预算与边缘守护 | 面向 1C1G/ARM 小内存设备设置磁盘/内存/日志/任务预算；接近阈值时自动限流、清理受控归档/缓存、暂停非关键后台任务并提示 | P2 | todo | server/agent/frontend | 预算配置、阈值触发、受控动作审计；对服务 CPU/内存/磁盘开销有基准 |
| ISSUE-043 | 备份恢复演练与 RPO/RTO 看板 | 定期在隔离临时目录执行受控恢复演练（不覆盖生产数据），验证备份完整性、记录恢复耗时与最近可恢复点，异常触发告警 | P2 | todo | scheduler-backup/alerts | 演练 Job 成功/失败/保留清理；不污染业务数据；记录 checksum、耗时、可恢复性结论 |
| ISSUE-044 | 连接与依赖拓扑可视化 | 汇总 SSH/面板活跃会话、systemd 服务依赖、Nginx upstream 指向、容器/端口映射与监听端口，生成可交互拓扑并关联日志/告警 | P2 | todo | host-monitoring/sites/containers/frontend | 拓扑快照 API/页面、端口冲突提示、主机离线降级；不引入外部图数据库 |


## 2. 活跃任务

### M1 基础骨架

| ID | 标题 | 优先级 | 状态 | 模块 | 验收摘要 |
|----|------|--------|------|------|----------|
| ISSUE-001 | 初始化 Cargo workspace、前端工程与 CI 门禁 | P1 | review | 工程 | 按架构 §3 建立 crate 骨架、依赖方向检查；web/ Vite+React+TS 可构建；fmt/clippy/test/lint/typecheck/build/文档链接/deny 门禁运行 |
| ISSUE-002 | 实现核心契约与配置加载 | P1 | review | core-contracts | ID/时间/权限/错误/ProblemDetails/配置结构 + 未知字段拒绝；黄金样例测试通过；OpenAPI 导出链路可运行 |
| ISSUE-003 | 三后端存储层与迁移基线 | P1 | review | storage | 仓储 trait + SQLite/PostgreSQL/MySQL 迁移与核心表（用户/角色/会话/settings/secrets/audit/jobs）；空库与升级迁移测试通过 |
| ISSUE-004 | Server↔Agent UDS 通信与能力框架 | P1 | review | server/agent | UDS 权限与 SO_PEERCRED 校验；JSON-RPC/SSE/文件流/WS 通道骨架；健康检查与能力发现；错误映射；契约测试 |
| ISSUE-005 | 初始化、认证、会话、TOTP、RBAC、API Token | P1 | review | users-rbac | 已完成 setup token/登录登出/CSRF/会话/限速锁定/RBAC/API Token/Bearer/密码/资料/会话管理/TOTP+恢复码；UT+IT 通过 |
| ISSUE-006 | 前端壳、OpenAPI 生成与认证页面 | P1 | review | frontend/server | 路由/布局/主题/i18n；生成类型客户端；setup/login/个人设置/用户角色页面；SSE/Job hooks 基础；门禁通过 |
| ISSUE-007 | 审计服务与通用 Job 调度器 | P1 | review | server/audit | 已实现持久 Job 队列/调度器/取消 API/启动恢复 reconciling 对账/Job 日志/SSE 主题过滤+Last-Event-ID 重放+overflow/前端 Job SSE 实时刷新与日志追加/按 kind 并发限额与同主机同目标串行（`claim_next_job_with_policy`）/全局 `Idempotency-Key` 中间件（24h 重放、`409 idempotency_conflict`、5xx 不缓存、过期清理、三后端迁移 0007）/Agent 操作记录 fencing（严格 token 单调、旧 token `stale_operation`、重复 op 重放/冲突、参数哈希、0600 原子写、operation_id 路径校验）；UT 覆盖调度策略/幂等存储/Agent 操作记录；待验收 |

### M2 主机、终端与文件

| ID | 标题 | 优先级 | 状态 | 模块 | 验收摘要 |
|----|------|--------|------|------|----------|
| ISSUE-008 | 主机信息、指标采集与历史存储 | P1 | review | host-monitoring | `/proc` 采集、SSE 推送、rollup 持久化与清理、查询降采样已实现并含 UT/IT；剩余开销/准确度基准记录 |
| ISSUE-009 | 进程与 systemd 服务管理 | P1 | review | host-monitoring | 进程分页/排序/结束确认；服务列表/启停/日志；参数校验与命令注入测试；审计；前端页面 |
| ISSUE-010 | Web 终端（PTY + WS） | P1 | review | terminal-files | 已实现并含 UT/IT：会话创建/WS 双向/resize/关闭、stream_id 映射、shell/cwd 白名单与环境清理、并发上限、Server+Agent 双端空闲/最大时长超时、Origin 同源校验、64KiB 帧上限、未连接回收；跨发行版 E2E 收尾 |
| ISSUE-011 | 文件管理与流式传输 | P1 | review | terminal-files | 已实现并含 UT/IT：路径规范化/受保护路径、读写/ETag/原子写、分块流式上传会话与清理、分块下载 Range/ETag/304/416、归档/解压 API+UI、审计；`openat2(RESOLVE_IN_ROOT\|RESOLVE_NO_MAGICLINKS)` + 父目录 fd 相对 `O_NOFOLLOW` 沙箱已完成（读写/删除/重命名/chmod/上传均不跟随最终符号链接，递归删除不跟随子符号链接，解压逐段拒绝符号链接/路径穿越并防 zip-slip；旧内核回退 `O_NOFOLLOW`），UT 覆盖符号链接逃逸/删除保护；剩余跨发行版 E2E |

### M3 容器与应用商店

| ID | 标题 | 优先级 | 状态 | 模块 | 验收摘要 |
|----|------|--------|------|------|----------|
| ISSUE-012 | Docker 引擎探测与安装引导、容器/镜像/网络/卷管理 | P1 | review | containers-apps | 已落地并含 UT/IT：`components.install` 引导安装/启用/校验；容器列表/详情/统计/删除/exec（`terminal.open` 容器 PTY）/日志；镜像拉取 Job/删除/清理（确认、引用冲突 409）；网络/卷列表创建删除（内置网络保护、使用中冲突 409、确认）；Docker daemon.json 受控配置（仅镜像加速/json-file 日志轮转/live-restore、读取脱敏、备份/保留权限/重启/失败回滚）；registry 登录/退出（stdin 密码、不泄漏审计/日志）；共享 `container_contract` 校验；前端完整容器页与审计；剩余真实 Docker 宿主端到端验收 → ISSUE-024 |
| ISSUE-013 | Compose Stack 与声明式应用商店 | P1 | review | containers-apps | 已落地并含 UT/IT：共享 `rspanel-stack` 变量 schema/受限模板渲染/Compose 安全校验；Agent 受管 stack 目录（`[stacks] root`）apply/up/down/restart/remove/logs 与失败回滚/漂移；Server/app 安装（secret 加密入 `secrets`、Compose 仅 `${RSPANEL_SECRET_*}`、`.env` 0600）、升级（新必填变量/复用旧 secret/失败回滚）、卸载（保留数据默认、删卷确认名称）与 Job/审计/SSE；自定义 Compose API；前端安装/升级/栈操作/日志与日志中心栈 Tab；官方仓库 3 模板；剩余真实 Docker 宿主端到端验收记录 → ISSUE-024 |
| ISSUE-045 | 应用商店独立仓库格式、多源同步与签名信任 | P1 | review | appstore/containers-apps/server | 已落地：官方公开仓库 `DingWH03/rspanel-appstore`、私有密钥仓库 `DingWH03/keys/rspanel-appstore`（key `official-2026`）、schema/脚本/索引签名/3 模板；RsPanel 侧源种子/CRUD、`app-store.sync` Job（受限 Git、固定 commit、哈希/Ed25519/TOFU/unsigned、快照缓存）、目录/详情 API 与源管理/目录页面、迁移与 UT/IT；已与 ISSUE-013 安装/升级/卸载闭环联动；A4/A5 已实现（私有源凭据、定时自动同步与快照清理） |

### M4 网站、数据库与安全

| ID | 标题 | 优先级 | 状态 | 模块 | 验收摘要 |
|----|------|--------|------|------|----------|
| ISSUE-014 | 网站与反向代理（Nginx/OpenResty 配置生命周期） | P1 | review | sites-proxy | 已实现并含 UT/IT：站点 CRUD + PATCH + reapply + 版本/备份/回滚、漂移检测、受控选项、HTTP→HTTPS/ACME 路径/TLS 渲染、失败恢复、页面编辑/状态/版本回滚；新增 `GET /sites/{id}/health` 按域名/wildcard 经 Agent curl 本机回环探测 HTTP/HTTPS 状态码/延迟/可达性，前端健康检查按钮与单测/IT |
| ISSUE-015 | 证书管理与 ACME HTTP-01 | P1 | review | sites-proxy | 已实现并含 UT/IT：证书 PEM/私钥大小与匹配校验、SAN/CN/有效期/指纹解析、Agent 受管存储 0600、列表/改名/自动续期/删除、站点证书域名覆盖校验与绑定/删除保护；ACME v2 HTTP-01 客户端（账户密钥持久化、ES256 JWS、订单/授权/挑战/CSR/finalize、挑战文件清理、`sites.cert_issue` Job、签发/手动续期 API、绑定站点自动 SSL apply、后台到期前自动续期调度与去重、失败状态/旧证书保留、证书页面与 mock ACME 单测/服务端 IT）；到期告警复用 `cert_expiry`；剩余真实 Let's Encrypt staging/生产域名验证与 challenge 清理现场记录 |
| ISSUE-016 | 数据库引擎管理（MySQL/PostgreSQL/Redis） | P1 | review | databases | 已落地并含 UT/IT：能力探测与 TCP 测试；`databases.install` Job（包映射/启动/初始化管理员/MariaDB socket、PostgreSQL runuser psql、Redis RESP requirepass+CONFIG REWRITE）；纳管已有实例（test_auth 验证）；启停/重启；数据库/用户/授权/回收/密码重置（白名单 SQL + 0600 defaults 文件/stdin/PGPASSWORD/RESP）；`database_accounts` 迁移 0006；管理员/用户凭据加密与审计 reveal（no-store、缺权限拒绝）；前端安装/纳管/实例/数据库/用户管理；剩余真实 MariaDB/PostgreSQL/Redis 三发行版安装/纳管/操作端到端验收记录 → ISSUE-024 |
| ISSUE-017 | 防火墙、SSH 加固确认窗口、fail2ban 与安全基线 | P1 | review | security-firewall | 已实现并含 UT/IT：UFW/firewalld 结构化规则与快照/apply/启停回滚、SSH 白名单片段+持久化确认窗口本地回滚、fail2ban 受管 jail/解封/组件安装、7 项基线、权限/审计/SSE 与前端页面；真实发行版防火墙/SSH 变更仍建议隔离环境验收记录 |

### M5 告警、插件、打包

| ID | 标题 | 优先级 | 状态 | 模块 | 验收摘要 |
|----|------|--------|------|------|----------|
| ISSUE-018 | 告警规则评估与通知通道 | P1 | review | audit-alerts | 已实现并含 UT/IT：metric/event/cert_expiry/agent_offline 规则、持续窗口、冷却/恢复/去重、确认/手动关闭抑制、SSE alerts/security、SMTP 与 Webhook（HMAC/重试 5 次/SSRF/DNS 固定）、加密凭据、测试发送、事件详情/投递/筛选页面 |
| ISSUE-019 | 审计导出与保留策略清理 | P1 | review | audit-alerts | 背景 SQL 保留清理与 CSV/NDJSON 导出（过滤/上限/权限/审计动作）已实现；补充 CSV 引号/换行转义、公式注入防护（前缀 '，NDJSON 保留原始值）、过滤/limit/未认证/非法格式与 `audit.export` 审计记录 IT；待发布验收 |
| ISSUE-020 | WASM 插件宿主 MVP 与示例插件 | P1 | review | plugin-system | 已实现并含 UT/IT：wasmtime 52 Component 加载与 fuel+epoch/StoreLimits 限额、最小拒绝 WASI 上下文、manifest/ABI/semver/权限词表与包限额/路径安全、Ed25519 签名策略、KV/日志/HTTP(SSRF)/notify/capability 代理、安装/inspect/升级/启停/重载/权限/卸载/RPC、UI ticket+严格 CSP+ETag、插件 actor/自动禁用审计与 SSE、前端插件管理与 PluginFrame 桥、`rspanel-ctl plugin pack|verify|keygen`、示例插件与打包产物、Smoke 校验；剩余 on-event/独立进程/仓库 SDK（v0.2+）与真实发行版 E2E（ISSUE-024） |
| ISSUE-021 | 打包（deb/rpm/pacman）、systemd 与安装初始化 | P1 | in-progress | packaging | 三格式包构建（x86_64/arm64 矩阵）、sysusers/tmpfiles、服务单元、setup-token/初始化、升级/卸载冒烟；文档/用户手册安装章节 |
| ISSUE-022 | 发布工具链与诊断命令 | P2 | in-progress | release/ctl | set-version/check-version、CHANGELOG/版本一致性检查、`rspanel-ctl doctor`、产物校验和与发布草稿流程 |

### N1 当前迭代（v0.1 功能补齐一）

**执行顺序**：收尾 `ISSUE-007`（Job 调度器/日志流/SSE）→ 收尾 `ISSUE-019`（审计导出与 API）→ `ISSUE-034`（面板设置与运维）→ `ISSUE-035`（系统工具箱与清理，P2 可选）。

`ISSUE-033`（统一日志/归档/日志中心/`access_events`）已完成并移入 [features.md](features.md)；日志增强（SSE 实时跟随、当前 SSH 会话、统计图、站点日志清理）已由 N2 的 `ISSUE-036` 收口，Compose Stack 日志随 N3-4 补齐。

| ID | 标题 | 优先级 | 状态 | 模块 | 验收摘要 |
|----|------|--------|------|------|----------|
| ISSUE-034 | 面板设置与运维（安全入口、HTTPS/绑定域名、面板备份与升级引导） | P1 | review | server/frontend/users-rbac | 已实现：安全入口路径（前缀路由/SPA base/404 拒绝）、运维信息、SQLite+config tar.gz 备份导出（排除 master.key）、`restore-backup` CLI、升级指引；HTTPS/绑定域名/可信代理按 `server.toml`（public_url/trusted_proxies）与反向代理部署指引配置（未内置 TLS 终止） |
| ISSUE-035 | 系统工具箱与受控清理 | P2 | review | host-monitoring/frontend | 已实现并含 UT/IT：主机工具箱摘要（主机名/OS/内核/运行时间/时区/包管理器/journald 占用/重启提示）；时区设置（IANA 校验、timedatectl 或 /etc/localtime 回退、confirm、审计）；journald vacuum（1-365 天确认、审计）；Docker 分类型 prune（containers/images/volumes/networks 确认、审计）；apt/dnf/pacman 只读更新检查；前端设置页工具箱卡片与 host:manage 权限门控；面板归档/站点日志清理复用日志中心受控清理；不提供任意命令执行 |

- N1 必选范围为收尾 ISSUE-007/ISSUE-019 + ISSUE-034；ISSUE-035 视进度作为可选项。
- N1 **不**纳入完整计划任务/备份体系（v0.2）、ACME/证书全流程（ISSUE-015）、数据库/容器/应用商店完整实现（M3/M4）、WASM 插件宿主（M5）与多机（M7/M8）；这些在 N2–N4 或后续里程碑推进。

### N2 安全与可观测性增强（下一阶段）

目标是先补齐安全边界和可观测性闭环，再大规模扩展业务模块；安全相关任务优先于业务功能。建议顺序：

| 顺序 | ID | 标题 | 优先级 | 状态 | 模块 | 验收摘要 |
|------|----|------|--------|------|------|----------|
| N2-1 | ISSUE-005 | 认证与账户安全收尾 | P1 | review | users-rbac/frontend | 已实现并含 UT/IT：API Token、登录限速/锁定、密码修改、个人资料、会话管理、TOTP+恢复码（加密存储、启用/关闭、登录校验/防重放/恢复码一次性）、审计；前端个人资料页 TOTP/Token/会话/密码/资料管理 |
| N2-2 | ISSUE-036 | 日志中心与连接监视增强 | P1 | review | logging/security/frontend | 已实现并含 UT/IT：SSE 实时日志流（面板增量游标/轮转 reset，服务/站点/容器增量去重）、当前 SSH 活跃会话与 ssh_logout、access_events 筛选/7 天统计图、`site_logs` 清理联动、当前日志下载与页面跟随；剩余 Compose Stack 日志转 N3-4 |
| N2-3 | ISSUE-008 | 主机指标持久化与实时推送 | P1 | review | host-monitoring/storage/frontend | 已实现并含 UT/IT：5s 采集写入 1m/5m rollup（CPU/内存/负载/磁盘按挂载点）、保留清理、from/to/metric/step 降采样查询、SSE `host.metrics` 广播、仪表盘 SVG 历史曲线、Agent 短时历史回退 |
| N2-4 | ISSUE-018 | 告警规则评估与通知通道 | P1 | review | audit-alerts/frontend | 已实现并含 UT/IT：metric/event/cert_expiry/agent_offline 规则后台评估、持续窗口、冷却/恢复/去重、确认/手动关闭抑制、告警事件 SSE、SMTP/Webhook（HMAC/重试/SSRF/DNS 固定）、加密通道凭据、测试发送、事件详情/投递/筛选页面 |
| N2-5 | ISSUE-017 | 防火墙、SSH 加固确认窗口、fail2ban 与基线 | P1 | review | security-firewall/frontend | 已实现并含 UT/IT：UFW/firewalld 规则校验/快照/apply/启停回滚、SSH 白名单片段+`sshd -t`+持久化确认窗口/Agent 本地定时回滚、fail2ban 受管 jail/解封/安装 Job、7 项基线+修复建议、权限/审计/SSE/安全中心页面 |

### N3 业务模块完整化（v0.1 功能补齐二）

目标是把已搭好骨架的宿主业务模块补齐到可用于日常运维的闭环；可与 N2 后半段部分并行，但依赖 N2 的 Job/指标/告警/安全基础。建议顺序：

| 顺序 | ID | 标题 | 优先级 | 状态 | 模块 | 验收摘要 |
|------|----|------|--------|------|------|----------|
| N3-1 | ISSUE-010 / ISSUE-011 | 终端与文件收尾 | P1 | review | terminal-files/frontend | 已实现并含 UT/IT：终端 shell/cwd 白名单、并发上限、双端超时、Origin 校验、帧上限、stream_id 清理；流式上传会话、Range/ETag 下载、归档/解压 API 与 UI；openat2 路径沙箱与符号链接防护（UT 覆盖）已完成；剩余跨发行版 E2E |
| N3-2 | ISSUE-014 / ISSUE-015 | 站点配置生命周期与证书 ACME | P1 | review | sites-proxy/frontend | 已实现并含 UT/IT：站点 PATCH/reapply/版本备份/回滚/漂移/受控选项、证书上传解析/匹配/存储/绑定/删除保护；ACME HTTP-01 签发/手动续期/绑定站点/定时自动续期/挑战清理与证书页面已落地，到期告警复用 `cert_expiry`；站点健康检查探测已实现（review），剩余真实 ACME 域名验收记录 |
| N3-3 | ISSUE-016 | 数据库引擎管理完整化 | P1 | review | databases/frontend | 已实现并含 UT/IT：安装 Job/纳管/启停/状态、数据库与用户/授权/回收/重置密码/凭据揭示审计、连通性测试、前端页面；剩余真实三发行版/三引擎适配验收记录；数据库备份恢复对接 v0.2 |
| N3-4 | ISSUE-012 / ISSUE-013 / ISSUE-045 | 容器完整化与 Compose/应用商店 | P1 | review | containers-apps/appstore/frontend | 容器统计/详情/exec/删除、镜像拉取 Job/删除/清理（确认/冲突）、网络/卷 CRUD、Docker daemon 受控配置/加速/registry 凭据、共享校验与前端管理页已实现并通过 UT/IT（真实 Docker 端到端归 ISSUE-024）；Compose Stack apply/up/down/restart/remove/logs、模板 manifest/变量 schema/渲染/部署升级/失败回滚/卸载与前端日志中心已实现并通过 UT/IT；独立官方应用商店仓库 + 用户 Git 仓库源、签名/TOFU、固定快照缓存与源 API/页面已实现；A4/A5 已实现（自动同步调度与快照清理、私有源凭据）；剩余真实 Docker 宿主端到端验收记录（ISSUE-024） |

### N4 插件、发布与硬化

| 顺序 | ID | 标题 | 优先级 | 状态 | 模块 | 验收摘要 |
|------|----|------|--------|------|------|----------|
| N4-1 | ISSUE-020 | WASM 插件宿主 MVP 与示例插件 | P1 | review | plugin-system/frontend | 已实现并含 UT/IT：wasmtime Component 运行时/限额/最小 WASI、包校验与签名策略、安装/启停/升级/卸载、KV/http/notify/capability 代理、UI ticket/严格 CSP iframe 桥、示例插件/CLI/前端页面、Smoke；剩余插件仓库/SDK/on-event/独立进程（v0.2+）与真实发行版 E2E（ISSUE-024） |
| N4-2 | ISSUE-021 / ISSUE-022 | 打包矩阵与发布工具链 | P1/P2 | in-progress | packaging/release/ctl | deb/rpm/pacman 在 x86_64/arm64 构建与安装/升级/卸载冒烟（含 rpm/pacman 实测）、Agent-only 包、产物校验和/发布草稿/诊断命令 |
| N4-3 | ISSUE-023 / ISSUE-024 | 安全审查与跨发行版/架构 E2E | P0/P1 | review | security/testing | ISSUE-023 首轮安全审查已完成（evidence: [security-audit.md](security-audit.md)）；ISSUE-024 发布流水线 `distro-e2e` 矩阵在 Debian 12 / Ubuntu 24.04 / Fedora / Arch × x86_64/aarch64 systemd 容器执行安装+smoke+重装升级，结果记录于 Actions 与发布归档 |
| N4-4 | ISSUE-025 / ISSUE-026 | 性能基准、文档收口与 v0.1 发布 | P1 | 已完成 | performance/docs/release | ✅ 性能基准记录见 [archive/2026-12-31-v0.1.0-performance.md](archive/2026-12-31-v0.1.0-performance.md)；features/roadmap/CHANGELOG/模块文档/中英用户手册完成 v0.1.0 收口；Release notes 由 CHANGELOG 生成并经 Actions 发布 |

### M6 硬化与发布

| ID | 标题 | 优先级 | 状态 | 模块 | 验收摘要 |
|----|------|--------|------|------|----------|
| ISSUE-023 | 安全审查与攻击面测试 | P0 | review | security | 已完成一轮审查并记录于 [security-audit.md](security-audit.md)：修复 UI ticket 常量时间校验、插件包落盘 0700 权限、插件 HTTP header 严格校验、应用源 HTTPS SSRF/IP 固定/禁重定向/协议白名单/ref 校验；新增 WASI 沙箱探测单测、iframe 桥伪造前端单测、恶意 tar 单测；复核认证/RBAC/CSRF/路径/归档/Agent 边界/默认配置；剩余真实发行版系统 E2E → ISSUE-024 与依赖 CI `cargo deny` 结果确认 |
| ISSUE-024 | 发行版/架构集成矩阵与 E2E | P1 | todo | testing | 在 Debian/Ubuntu、Fedora 系、Arch（x86_64/arm64）systemd 环境验证安装/升级与模块黄金路径；记录未覆盖项 |
| ISSUE-025 | 性能基准与资源预算验证 | P1 | 已完成 | performance | ✅ 已记录 2026-12-31 Debian 12 arm64 基线（RSS、API p50/p95/p99、前端首屏体积、构建产物）至 [archive/2026-12-31-v0.1.0-performance.md](archive/2026-12-31-v0.1.0-performance.md)；未测项目与限制已标注 |
| ISSUE-026 | 文档收口、用户手册与 v0.1 发布 | P1 | 已完成 | docs/release | ✅ 已完成 2026-12-31：features/roadmap/CHANGELOG/模块文档/中英用户手册 v0.1.0 同步；Gate/打包/跨发行版 Actions E2E 通过后发布 v0.1.0 |

### M7 多机基础（v0.2）

| ID | 标题 | 优先级 | 状态 | 模块 | 验收摘要 |
|----|------|--------|------|------|----------|
| ISSUE-027 | Agent Gateway、PKI、主机注册/审批与证书生命周期 | P1 | todo | gateway/multi-host | mTLS 7443 出站 WSS、多路复用帧/流控/取消、内部 CA 与证书 SAN/轮换/吊销、enrollment token/审批、主机状态机/心跳/离线/退役；Gateway 限流与安全测试（[multi-host.md](multi-host.md) §3-4/§12） |
| ISSUE-028 | `host_id` 全链路数据/API/协议与远程传输适配 | P1 | todo | core/storage/server/agent | 迁移回填 `local` 与复合唯一；API `/hosts/{host_id}/...` 与创建/操作必填 `host_id`；`AgentRegistry`/`GatewayTransport`；Job/审计/事件/终端/文件会话主机绑定；旧 `local` 行为回归测试 |
| ISSUE-029 | 远程 Job 围栏对账、恢复强化与滚动升级 | P1 | todo | server/agent | `operation_id`/`fencing_token`/`reconciling`/`operations.*` 对账、Agent 操作日志、SSH 待确认事务持久化崩溃恢复、Agent-only 包与排空/健康检查/失败回滚升级 Job；安全/恢复测试 |
| ISSUE-030 | 多机前端与页面主机上下文 | P1 | todo | frontend | 顶部主机选择器、主机级路由/查询 `host_id`、SSE 主机过滤、`:host_id` 表单默认、离线主机禁用与 `503 host_offline` 提示、多机任务/审计/告警页过滤；E2E/组件测试 |

### M8 多机运营（v0.3）

| ID | 标题 | 优先级 | 状态 | 模块 | 验收摘要 |
|----|------|--------|------|------|----------|
| ISSUE-031 | 主机组、批量操作与主机范围授权 | P1 | todo | users-rbac/multi-host | 主机组模型/接口；角色绑定 `global/host_group/host`；Token `host_scope`；插件 `capability:<id>@<scope>`；有效权限交集与越权矩阵；批量只读/受控批量操作按主机独立 Job/审计 |
| ISSUE-032 | 多机监控/告警/审计与容量安全硬化 | P1 | todo | host/alerts/audit/perf | 跨主机查询与按语义聚合、告警主机选择器与按主机 fingerprint/离线评估、审计按主机过滤/导出；≥100 主机容量基准、Gateway/控制面安全审查与未验证项归档 |

## 3. v0.2 及以后（其他候选，不纳入 v0.1 验收）

- **计划任务与备份**（[scheduler-backup.md](modules/scheduler-backup.md)）：Cron 调度器、备份策略/存储（本地/S3/WebDAV）、恢复、保留策略、面板数据库/配置的定期备份；新增权限 `scheduler:*`/`backups:*`（面板最小备份/恢复导出已由 N1 ISSUE-034 先覆盖）。
- **运行环境管理**：PHP-FPM 运行环境与站点类型；Node.js / Python / Java 等受管运行环境（后续版本评估）；伪静态模板。
- **站点高级能力**：重定向、安全头、缓存、限流、防盗链、WAF/CC 防护规则、自定义片段（带校验）；DNS-01 证书；站点日志实时尾随（基础固定日志与日志中心由 N1 ISSUE-033 覆盖）。
- **数据库工具与增强**：phpMyAdmin / pgAdmin（可选容器化部署）、慢查询/参数管理、远程数据库纳管、全量备份恢复、Redis ACL。
- 插件 SDK/CLI、插件仓库/签名信任根、更多 host ABI 与事件订阅；独立插件进程评估。
- 通知通道扩展（钉钉/企微/Telegram 等）、告警静默/维护窗口/分组、通知模板。
- 容器：Podman 适配、单容器创建表单、应用模板升级迁移动作、日志实时流。
- 系统更新管理、SELinux/AppArmor 状态、nftables 后端、SSH 公钥管理。
- OIDC/SSO、Passkey、资源级细粒度权限；审计转发/哈希链；Prometheus 指标导出。
- **用户与会话增强**：登录通知、会话设备管理、可疑登录提示、密码过期策略（见 [users-rbac.md](modules/users-rbac.md) §7）。
- 国际化更多语言、移动端适配优化、无障碍审计。

## 4. 已知风险与待决事项（汇总）

| 事项 | 说明 | 处理 |
|------|------|------|
| Agent 以 root 运行 | 最大攻击面；server 被攻陷仍可调用白名单能力 | 能力白名单/参数校验/审计/安全测试；见 [security-model.md](security-model.md) §5 |
| WASM 插件同进程 | wasmtime 沙箱依赖；资源隔离需充分测试 | 严格 host ABI/限额/自动禁用；后续评估独立进程 |
| 跨发行版差异 | 包名/服务/配置路径差异 | 能力探测 + 适配层 + 矩阵验证（ISSUE-024） |
| 三数据库后端复杂度 | SQL 方言/迁移/测试成本 | 逻辑模型统一 + 三套迁移 + CI 矩阵 |
| 文档与实现同步 | 文档驱动容易漂移 | 契约测试 + PR 清单 + ISSUE-023/026 收口检查 |
| 单控制面信任根 | 多机下 server/CA 失陷影响已注册主机；远程 Agent 认证/CA 保护是关键 | 非特权 server 沙箱、CA 私钥最小权限/隔离、主机范围 RBAC/Token/插件、操作围栏/回滚/本地日志、M7 安全评审（[multi-host.md](multi-host.md) §6、[security-model.md](security-model.md) §3.3/§5） |
| 用户手册实现前为规划稿 | 安装/界面在实现后可能调整 | 实现阶段同步更新中英用户手册 |

## 5. 已记录的架构/工程问题（持续迭代，不遗漏）

> 来源：2026-12-30 应用商店/站点迭代后的架构与 GUI 评审；后续按优先级逐项收敛，解决后更新本表。

| # | 问题 | 影响 | 计划处理 |
|---|------|------|----------|
| A1 | 数据库迁移无版本记录，启动时重复执行全部 SQL（当前仅兼容 `CREATE IF NOT EXISTS`） | 后续 ALTER/索引变更风险高，PG/MySQL 迁移难以演进 | ✅ 已处理（2026-12-30）：新增 `schema_migrations` 版本表与增量执行器（旧库自动基线 0001–0004，`migrate()` 幂等单测与 `0005_app_stacks.sql` 已使用 ALTER） |
| A2 | 应用仓库/模板校验逻辑在 `scripts/storelib.py` 与 server `appstore.rs` 重复实现 | 规则易漂移，安全边界不一致 | 进行中：已新增共享 `rspanel-stack`（manifest 变量 schema、受限模板渲染、Compose 安全校验，供 server 预校验与 Agent apply 复用）；剩余将 `appstore.rs` 同步校验与 `storelib.py` 模板/Compose 规则收敛到共享 crate/共享夹具 |
| A3 | 应用源同步依赖 `git`/`openssl`/`timeout` 外部命令；HTTPS 远程仅校验 scheme，缺 DNS 后私网/链路本地/元数据 IP 拦截与重定向限制 | 运行环境依赖与 SSRF/供应链风险 | 已处理（2026-12-31）：HTTPS 源解析并拒绝私网/环回/链路本地/元数据地址，`http.curloptResolve` 固定解析地址防 rebinding、`http.followRedirects=false`、`GIT_ALLOW_PROTOCOL` 白名单、拒绝 userinfo、校验 git ref，并加单测；剩余外部 `git`/`openssl` 依赖与纯 Rust 实现评估保留后续 |
| A4 | 应用源 `auto_sync` 已入库但无定时调度；旧快照/缓存目录无保留清理 | 目录不会自动更新，长期占用磁盘 | ✅ 已处理（2026-12-31）：后台调度器按源 `sync_interval_hours` 创建 `app-store.sync` Job（默认 300s tick，防同源活跃任务重复）；按保留策略清理旧快照 DB/缓存目录（active/awaiting_trust/被 stack 引用 + 最近 N 个 superseded，默认 2；`RSPANEL_APPSTORE_SNAPSHOT_KEEP`）；`auto_sync` 调度/清理与 IT 单测 |
| A5 | 私有应用源凭据（`auth_secret_id`）预留但未实现，同步会返回未实现错误 | 私有 Git 仓库无法作为应用源 | ✅ 已处理（2026-12-31）：`secrets` 表加密存储用户名/密码（AAD `app_source:<id>:auth`），创建/更新/清除/删除源联动清理；同步时临时 0700 askpass 脚本 + 受限环境注入、禁 credential helper/终端提示、错误脱敏；DTO/审计/日志不泄漏；API/IT 覆盖 |
| A6 | 服务端 `handlers/modules.rs` 过大（sites/certs、alerts、audit 等混杂） | 维护/评审成本高 | ✅ 已处理（2026-12-31）：拆分为 `sites.rs`、`alerts.rs`、`audit.rs`、`settings.rs`、`workloads.rs`，删除 `modules.rs`；`rspanel-storage` 同步拆分为 `models.rs` + 17 个 `store_*.rs` 领域实现 + `tests.rs`，公开 API 不变并有存储/服务端测试保护 |
| A7 | 站点健康检查探测细化尚未完成 | 站点健康检查闭环待补 | ✅ 已处理（2026-12-31）：新增按需 `sites.health_check`/`GET /sites/{id}/health`（curl 本机回环 + Host/SNI resolve、wildcard 映射 www、状态码/延迟/错误/总体 ok），前端站点页健康检查按钮、host 单测与 `sites_it`；ACME 真实域名验收留待 ISSUE-024 |
| A8 | 迁移/旧数据未做升级兼容验证（新增表以外） | 老版本升级需确认 | 发布前升级/回滚 smoke 与矩阵验证（ISSUE-024） |
| A9 | 依赖安全告警临时忽略：`rsa` Marvin（sqlx-mysql 传递）、`libsqlite3-sys 0.30.1` 捆绑 SQLite CVE-2026-119375（sqlx-sqlite 版本约束）、`chrono` 不再维护 | CI `cargo deny`/`cargo audit` 阻塞 | 已在 `deny.toml` 与 security workflow 明确记录并临时忽略；跟踪 sqlx 升级以替换 libsqlite3-sys、评估替换 rsa/chrono；本地 SQLite 文件为 root/rspanel 受信路径，降低 CVE 可利用面 |
| G1 | GUI 偏工程后台风格，应用商店卡片缺图标/截图/风险高亮，窄屏侧栏未抽屉化 | 视觉层次与移动端体验待提升 | ✅ 已处理（2026-12-31）：移动端侧栏固定抽屉 + 遮罩/aria 标签；应用商店卡片图标（`GET /api/v1/app-store/snapshots/{snapshot}/apps/{app}/{version}/icon` 仅服务校验快照内白名单 icon，`apps:read`、nosniff/CSP/私有缓存，失败回退首字母）、deprecated 与签名/信任分级徽标及风险色边框；统一可访问确认/输入弹窗替换全部 `window.confirm`/`window.prompt`（焦点陷阱、Esc/遮罩关闭、焦点恢复、`aria-modal`/labelledby、危险操作默认聚焦取消、Enter 提交、`prefers-reduced-motion` 与 `focus-visible`）；截图展示留待仓库格式扩展（v0.2 可选） |
| G2 | 前端 bundle 主 chunk >500 KiB 警告 | 首屏性能与缓存粒度一般 | ✅ 已处理（2026-12-31）：全部页面路由 React.lazy/Suspense 懒加载 + Vite manualChunks 拆分 react/router/xterm；构建主 chunk 约 54 KiB、xterm 约 292 KiB 独立懒加载，无 >500 KiB 警告（vendor 空 chunk 已移除） |

### 执行环境事件记录（2026-12-30，已恢复）

- 曾出现所有 `shell` 工具启动 `/bin/bash` 失败：
  `/bin/bash: symbol lookup error: /bin/bash: undefined symbol: fchmod, version GLIBC_2.17`（exit 127）；`env -u LD_LIBRARY_PATH -u LD_PRELOAD` 无法绕过，文件工具正常。
- 处理：宿主/OpenCode 会话环境重启后已恢复，`shell` 可正常执行 cargo/git/打包命令。
- 后续防复发：若再次出现，优先重启宿主会话/检查系统 libc 与 ld.so.cache；期间可通过文件工具记录进度，恢复后从打包验收继续。
