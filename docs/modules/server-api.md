# Web 服务与业务编排模块（rspanel-server）

> 实现状态（v0.1.0 未发布）：已实现认证/用户角色、主机/服务/进程、持久化 Job 调度器（队列/并发/取消/启动 reconciling 对账）与 SSE（主题/主机过滤+Last-Event-ID 重放+overflow）、文件、终端桥接、站点、数据库能力、容器/镜像、应用预览、安全概览、审计导出/保留清理、告警 CRUD、插件列表/ticket、设置、日志中心、OpenAPI 与 SPA 内嵌。限流、TOTP、API Token、告警评估发送、WASM 宿主仍待实现。

## 1. 职责与边界

- 提供 `/api/v1` REST API、OpenAPI 文档、SPA 静态资源（默认内嵌构建产物，可 `--web-root` 覆盖）、SSE `/api/v1/events`、WS `/api/v1/ws/terminal/{id}` 入口。
- 认证/会话/CSRF/RBAC 中间件、请求追踪、限流、安全响应头、Problem Details 错误输出。
- 业务应用服务：用户/角色、站点/数据库/容器/应用/安全等模块的编排、Job 队列与执行器、EventBus、告警评估、插件宿主集成、审计记录。
- 通过 `AgentRegistry` + `rspanel-agent-client` 按 `host_id` 调用 Agent（本地 `UnixSocketTransport`；M7+ 远程 `GatewayTransport` 经内嵌 `rspanel-gateway`）；不直接访问宿主系统路径/命令。
- **不负责**：宿主操作实现（Agent 领域 crate）、前端 UI、数据库驱动 SQL 细节（`rspanel-storage`）。

## 2. 目录结构（规划）

```text
crates/rspanel-server/src/
├── main.rs / lib.rs        # 启动、配置加载、依赖装配（AppState）
├── state.rs                # AppState：db、AgentRegistry、Gateway、event bus、job scheduler、plugin manager…
├── api/
│   ├── router.rs           # 路由汇总与权限标注
│   ├── middleware/         # request_id、auth、csrf、rbac、rate_limit、security_headers
│   ├── problem.rs          # ApiError → Problem Details
│   └── handler/            # 按模块拆分，仅做提取/校验/调用 service/映射响应
├── service/                # 应用服务（按模块拆分）：事务、Job 创建、审计、事件
├── jobs/                   # Job 调度器、执行器、各 kind 编排
├── events/                 # EventBus、SSE 网关、权限过滤、短时重放缓冲
├── static_assets.rs        # rust-embed / 文件系统回退、SPA fallback、缓存头
└── openapi.rs              # utoipa ApiDoc 汇总与导出
```

## 3. 状态与依赖装配

`AppState`（`Arc` 共享）包含：`Db`（仓储集合/连接池）、`AgentRegistry`（按 `host_id` 选择 `AgentTransport` 并缓存协议版本/能力/连接状态）、可选 `GatewayHandle`、`EventBus`（broadcast）、`JobScheduler` 句柄、`PluginManager`、`AlertEvaluator`、`Config`、`Clock`（测试可注入）。不把锁保护的全局可变状态放进业务代码；限速器/会话缓存等使用 `dashmap`/分片锁并设上限。主机离线仅影响该主机的 transport 调用，不影响控制面就绪与其他主机。

## 4. 通用 API 端点

| 方法/路径 | 权限 | 说明 |
|-----------|------|------|
| `GET /healthz` | 公开 | 进程存活，返回 `{status:"ok"}` |
| `GET /readyz` | 公开 | **仅控制面就绪**（配置/数据库迁移/调度器/事件总线/插件管理器/Gateway 配置）；不检查任何单主机在线；未就绪 503（不含敏感细节） |
| `GET /hosts`、`GET /hosts/{host_id}/health` | `hosts:read` / 认证 | 主机列表/健康摘要（含 `status`/`last_seen_at`/能力）；v0.1 仅 `local`；多机端点见 [multi-host.md](../multi-host.md) §5 |
| `POST /hosts/enrollment-tokens`、`POST /hosts/{id}/approve` 等 | `hosts:manage` | 多机主机注册/审批/禁用/退役/升级（M7+；v0.1 不启用） |
| `GET /api/v1/events` | 认证 + 主题权限 | SSE 事件流（见 [protocols.md](../protocols.md) §3.1） |
| `GET /api/v1/system/info` | 认证 | 版本、构建信息、主机名、当前用户/权限摘要（非敏感） |
| `GET /api/v1/jobs` / `GET /api/v1/jobs/{id}` | 认证（按 Job 归属/权限过滤） | 任务列表/详情 |
| `POST /api/v1/jobs/{id}/cancel` | 认证（创建者或对应管理权限） | 取消任务（202/409） |
| `GET /api/v1/jobs/{id}/logs` | 认证（同上） | 任务日志游标分页（`after_seq`、`limit`） |
| `GET /api/v1/settings` | `settings:read` | 非敏感设置（站点名、保留策略、通知开关等；敏感配置只返回 `has_*`） |
| `PATCH /api/v1/settings` | `settings:manage` | 更新设置（白名单字段 + 校验 + 审计） |
| `POST /api/v1/settings/test/*` | `settings:manage` / 对应 `*:manage` | 测试通知通道、Agent 连接等 |
| `GET /api/v1/system/capabilities` | 认证 | Agent 探测的能力摘要（供前端禁用/引导） |
| `POST /api/v1/hosts/{host_id}/reconnect` | `hosts:manage` | 触发 server 重新探测/重连指定主机 Agent（运维辅助） |

> 各业务模块端点见各自模块文档；注册路由时通过 `RequirePermission` 显式声明，路由级缺省拒绝。

## 5. Job 调度器设计（server 侧）

- **存储**：`jobs`、`job_logs`（见 [data-model.md](../data-model.md)）；Job 含 `host_id`、`operation_id`、`fencing_token`、`lease_expires_at`。启动恢复：将租约过期的 `running/cancelling` 转入 `reconciling`（不直接失败），随后/重连后经 Agent `operations.status/list` 对账；仅幂等/可重入编排允许自动重放，非幂等操作必须人工触发新 attempt；`queued` 可按策略重新入队。
- **调度**：进程内 `JobScheduler` 维护按 `host_id` 的队列/目标锁与全局/主机级并发信号量（如包安装/数据库安装全局 1，容器拉取 2，站点 apply 按 `host_id+site` 串行；主机离线暂停其队列或快速失败）；从 DB 取 `queued` 任务（启动/创建时入队并触发 wake）；单 server 实例约束见 [detailed-design.md](../detailed-design.md) §14。
- **执行器注册**：`JobHandler` trait/函数按 `kind` 注册，入参 `JobContext { job_id, request_id, actor, agent, db, event_bus, cancel_token }`；执行时更新状态、进度、日志（批量写库 + SSE 广播），返回结果或 `JobError`。
- **取消**：`cancel_requested_at` 置位 + `CancellationToken`；Agent 侧经本地 RPC 取消/远程 `CANCEL` 帧传递取消（支持的方法返回 `cancelled`）；断连时取消意图持久化，重连后先取消再对账；无法立即中止的步骤在安全边界终止并保持一致性。
- **进度事件**：`job.created`、`job.progress`、`job.log`、`job.finished`（SSE `job` topic）；创建 Job 时若请求来自 SSE 客户端不需要额外订阅，客户端按 `job_id` 过滤或服务端按连接权限推送。

## 6. EventBus 与 SSE 网关

- `EventBus` 为 tokio `broadcast`（容量有界，如 1024），事件结构 `DomainEvent { topic, event_type, ts, payload, host_id?, min_permission?, owner_user_id? }`。
- SSE 网关：连接时完成认证与主题解析（`topics` + 可选 `host_id`）→ 订阅 broadcast → 过滤（主题权限、主机范围、Job 归属/权限、插件通知权限）→ 转为 SSE 信封（payload 保留 `host_id`）；每连接有界队列（`mpsc` 512）与 15s 心跳；`Last-Event-ID` 通过每连接/全局小环形缓冲（5 分钟、总条数上限）短时重放；慢消费者丢弃可合并主题并发送 `stream.overflow` 或断开。主题名为 `host`（事件类型 `host.metrics` 等），不使用 `host:metrics`。
- 反向代理提示：文档要求禁用响应缓冲（`X-Accel-Buffering: no`），部署文档给出 Nginx/Caddy 配置示例。

## 7. 静态资源与前端

- 构建时通过 `rust-embed` 内嵌 `web/dist`（feature 可关闭以便前端热更新），`index.html` 返回 `Cache-Control: no-cache`，带内容哈希的资源长缓存；SPA fallback 到 `index.html`（排除 `/api`、`/healthz`、`/readyz`）。
- 安全头：API 默认 `Cache-Control: no-store`；HTML 设置 CSP（脚本仅同源/构建产物 `'self'`，禁用内联脚本除非构建需要 nonce/hash；`frame-ancestors 'none'`）；插件 UI 静态资源走独立路由 `/plugin-ui/<plugin_id>/<version>/...`（短期 `ui_ticket`，不依赖 Cookie；见 [plugin-system.md](plugin-system.md)）。
- 前端开发模式：`--web-root web/dist` 或反向代理 Vite dev server；CORS 默认关闭（同源开发代理）。

## 8. 错误、日志、限流与可观测性

- `ApiError` 枚举：`Unauthorized`、`Forbidden`、`Csrf`、`Validation(errors)`、`NotFound`、`Conflict`、`HostOffline(host_id)`、`HostDisabled/HostRetired`、`DependencyMissing`、`AgentOutOfDate`、`StaleOperation`、`RateLimited(retry_after)`、`AgentUnavailable`、`AgentTimeout`、`AgentRpc(code)`、`Database`、`Unsupported`、`Internal`；`IntoResponse` 统一输出 Problem Details（含 `code`、`request_id`、相关 `host_id`）并记录错误日志（不含敏感值）。
- 日志：`tracing` + `tracing-subscriber` JSON/紧凑格式；字段包含 request_id/method/path/status/latency_ms；敏感头（Cookie/Authorization）与 body 不记录。
- 限流：按 IP/用户/路由桶（登录、setup、终端创建、文件上传、Agent 代理等），内存滑动窗口；超出返回 429 + `Retry-After`。
- 健康：`/healthz` 仅进程；`/readyz` 检查 DB ping 与 Agent `/health/v1`（缓存状态，避免每次请求阻塞）。

## 9. 关键流程

- 创建资源并触发 Agent（如站点 apply）：Handler 校验 DTO → `HostContext` 解析/校验 `host_id` 与主机范围 → Service 检查权限/冲突/幂等 → 事务写登记（含 `host_id`） + Job(queued, `host_id`/`operation_id`) + 审计 → 返回 202 → Job 执行器经 `AgentRegistry` 调用目标主机 Agent（携带围栏令牌）→ 更新状态与事件（含 `host_id`）；断开/超时进 `reconciling` 对账。
- 直接读取宿主（如容器列表）：Handler 鉴权 → Service 调 AgentClient（带超时/request_id/actor）→ 映射 DTO（不泄露内部字段）→ 返回；不写审计（只读），错误透传映射。
- 敏感凭据查看：Service 校验 `secrets:reveal` → 解密（内存短暂）→ 写审计（动作 `secrets.reveal`）→ 返回短时字段；不缓存。

## 10. 权限与审计

- 所有写操作与敏感读取（凭据显示、文件下载敏感路径、终端、导出）写审计；审计写入失败按策略：关键安全操作失败则拒绝操作（fail-closed），普通只读/列表可仅记录日志。
- 支持的审计动作由各模块登记；server-api 负责统一 API：`audit.record(AuditEntry)`（在事务内或独立短事务）。

## 11. 验收要点（v0.1）

- 请求 ID、Problem Details、CSRF、会话、RBAC、限流中间件有集成测试；未声明权限的新路由默认不可访问。
- Job 状态机/取消/重启恢复/日志截断/并发限流有测试；SSE 断线重连与 `Last-Event-ID` 行为可验证。
- `/healthz`、`/readyz` 与 Agent 离线降级行为符合 [detailed-design.md](../detailed-design.md) §13。
- OpenAPI 导出与前端类型生成脚本可运行且 CI 校验无漂移。

> 补充（v0.1.0）：新增 `GET /api/v1/hosts/{host_id}/components`（`host:read`）与 `POST /api/v1/hosts/{host_id}/components/install`（`sites:manage` / `containers:manage`，202 + Job、审计与 SSE `job.finished`）。

> 补充（N1）：新增 `/api/v1/system/ops-info`、`/api/v1/system/upgrade-info`、`/api/v1/system/backup/export`（SQLite 备份导出）；`rspanel-ctl restore-backup` 提供离线恢复；安全入口/HTTPS/绑定域名可写配置仍待完成。
