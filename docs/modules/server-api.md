# Web 服务与业务编排模块（rspanel-server）

## 1. 职责与边界

- 提供 `/api/v1` REST API、OpenAPI 文档、SPA 静态资源（默认内嵌构建产物，可 `--web-root` 覆盖）、SSE `/api/v1/events`、WS `/api/v1/ws/terminal/{id}` 入口。
- 认证/会话/CSRF/RBAC 中间件、请求追踪、限流、安全响应头、Problem Details 错误输出。
- 业务应用服务：用户/角色、站点/数据库/容器/应用/安全等模块的编排、Job 队列与执行器、EventBus、告警评估、插件宿主集成、审计记录。
- 通过 `rspanel-agent-client` 调用 Agent；不直接访问宿主系统路径/命令。
- **不负责**：宿主操作实现（Agent 领域 crate）、前端 UI、数据库驱动 SQL 细节（`rspanel-storage`）。

## 2. 目录结构（规划）

```text
crates/rspanel-server/src/
├── main.rs / lib.rs        # 启动、配置加载、依赖装配（AppState）
├── state.rs                # AppState：db、agent client、event bus、job scheduler、plugin manager…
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

`AppState`（`Arc` 共享）包含：`Db`（仓储集合/连接池）、`AgentClient`、`EventBus`（broadcast）、`JobScheduler` 句柄、`PluginManager`、`AlertEvaluator`、`Config`、`Clock`（测试可注入）。不把锁保护的全局可变状态放进业务代码；限速器/会话缓存等使用 `dashmap`/分片锁并设上限。

## 4. 通用 API 端点

| 方法/路径 | 权限 | 说明 |
|-----------|------|------|
| `GET /healthz` | 公开 | 进程存活，返回 `{status:"ok"}` |
| `GET /readyz` | 公开 | 数据库与 Agent 就绪状态；未就绪 503（不含敏感细节） |
| `GET /api/v1/events` | 认证 + 主题权限 | SSE 事件流（见 [protocols.md](../protocols.md) §3.1） |
| `GET /api/v1/system/info` | 认证 | 版本、构建信息、主机名、当前用户/权限摘要（非敏感） |
| `GET /api/v1/jobs` / `GET /api/v1/jobs/{id}` | 认证（按 Job 归属/权限过滤） | 任务列表/详情 |
| `POST /api/v1/jobs/{id}/cancel` | 认证（创建者或对应管理权限） | 取消任务（202/409） |
| `GET /api/v1/jobs/{id}/logs` | 认证（同上） | 任务日志游标分页（`after_seq`、`limit`） |
| `GET /api/v1/settings` | `settings:read` | 非敏感设置（站点名、保留策略、通知开关等；敏感配置只返回 `has_*`） |
| `PATCH /api/v1/settings` | `settings:manage` | 更新设置（白名单字段 + 校验 + 审计） |
| `POST /api/v1/settings/test/*` | `settings:manage` / 对应 `*:manage` | 测试通知通道、Agent 连接等 |
| `GET /api/v1/system/capabilities` | 认证 | Agent 探测的能力摘要（供前端禁用/引导） |
| `POST /api/v1/agent/reconnect` | `settings:manage` | 触发 server 重新探测 Agent（运维辅助） |

> 各业务模块端点见各自模块文档；注册路由时通过 `RequirePermission` 显式声明，路由级缺省拒绝。

## 5. Job 调度器设计（server 侧）

- **存储**：`jobs`、`job_logs`（见 [data-model.md](../data-model.md)）。启动时恢复：将租约过期的 `running/cancelling` 标记 `failed(reason=interrupted)`；对 `queued` 按策略重新入队（执行器必须幂等/可补偿，站点/容器/数据库编排在 Agent 侧有状态校验）。
- **调度**：进程内 `JobScheduler` 维护并发信号量（按 kind 配置，如 `pkg`/`databases.install` 全局 1，`apps.install` 2，`sites.apply` 按 site 串行）；从 DB 取 `queued` 任务（启动/创建时入队并触发 wake）；单 server 实例约束见 [detailed-design.md](../detailed-design.md) §14。
- **执行器注册**：`JobHandler` trait/函数按 `kind` 注册，入参 `JobContext { job_id, request_id, actor, agent, db, event_bus, cancel_token }`；执行时更新状态、进度、日志（批量写库 + SSE 广播），返回结果或 `JobError`。
- **取消**：`cancel_requested_at` 置位 + `CancellationToken`；Agent 侧长操作通过流式连接关闭传递取消（支持的方法返回 `cancelled`）；无法立即中止的步骤在安全边界终止并保持一致性。
- **进度事件**：`job.created`、`job.progress`、`job.log`、`job.finished`（SSE `job` topic）；创建 Job 时若请求来自 SSE 客户端不需要额外订阅，客户端按 `job_id` 过滤或服务端按连接权限推送。

## 6. EventBus 与 SSE 网关

- `EventBus` 为 tokio `broadcast`（容量有界，如 1024），事件结构 `DomainEvent { topic, event_type, ts, payload, min_permission?, owner_user_id? }`。
- SSE 网关：连接时完成认证与主题解析 → 订阅 broadcast → 过滤（主题权限、Job 归属/权限、插件通知权限）→ 转为 SSE 信封；每连接有界队列（`mpsc` 512）与 15s 心跳；`Last-Event-ID` 通过每连接/全局小环形缓冲（5 分钟、总条数上限）短时重放；慢消费者丢弃可合并主题并发送 `stream.overflow` 或断开。
- 反向代理提示：文档要求禁用响应缓冲（`X-Accel-Buffering: no`），部署文档给出 Nginx/Caddy 配置示例。

## 7. 静态资源与前端

- 构建时通过 `rust-embed` 内嵌 `web/dist`（feature 可关闭以便前端热更新），`index.html` 返回 `Cache-Control: no-cache`，带内容哈希的资源长缓存；SPA fallback 到 `index.html`（排除 `/api`、`/healthz`、`/readyz`）。
- 安全头：API 默认 `Cache-Control: no-store`；HTML 设置 CSP（脚本仅同源/构建产物 `'self'`，禁用内联脚本除非构建需要 nonce/hash；`frame-ancestors 'none'`）；插件 iframe 使用单独路由与策略（见插件模块）。
- 前端开发模式：`--web-root web/dist` 或反向代理 Vite dev server；CORS 默认关闭（同源开发代理）。

## 8. 错误、日志、限流与可观测性

- `ApiError` 枚举：`Unauthorized`、`Forbidden`、`Csrf`、`Validation(errors)`、`NotFound`、`Conflict`、`RateLimited(retry_after)`、`AgentUnavailable`、`AgentTimeout`、`AgentRpc(code)`、`Database`、`Unsupported`、`Internal`；`IntoResponse` 统一输出 Problem Details 并记录错误日志（含 request_id，不含敏感值）。
- 日志：`tracing` + `tracing-subscriber` JSON/紧凑格式；字段包含 request_id/method/path/status/latency_ms；敏感头（Cookie/Authorization）与 body 不记录。
- 限流：按 IP/用户/路由桶（登录、setup、终端创建、文件上传、Agent 代理等），内存滑动窗口；超出返回 429 + `Retry-After`。
- 健康：`/healthz` 仅进程；`/readyz` 检查 DB ping 与 Agent `/health/v1`（缓存状态，避免每次请求阻塞）。

## 9. 关键流程

- 创建资源并触发 Agent（如站点 apply）：Handler 校验 DTO → Service 检查权限/冲突/幂等 → 事务写登记 + Job(queued) + 审计 → 返回 202 → Job 执行器调用 Agent → 更新状态与事件。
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
