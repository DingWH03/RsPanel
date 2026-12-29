# ADR-0012: 异步 Job 模型与事件总线

- 状态：Accepted
- 日期：2026-12-29
- 相关文档/代码：[detailed-design.md](../detailed-design.md) §5、[modules/server-api.md](../modules/server-api.md)、[protocols.md](../protocols.md) §3-4

## 背景

宿主管理操作（安装软件包、应用 Nginx 配置、拉取镜像、部署 Compose、安装数据库等）耗时且可能失败/需要取消；同步 HTTP 长等待会消耗连接、难以展示进度与日志，也不利于重启恢复。同时前端需要实时监控、任务进度/日志、告警与资源状态通知。需要统一的异步执行模型与事件流，避免各模块自造后台任务/轮询协议。

## 决策

- **Job 实体**：所有耗时/有外部副作用的修改操作创建 `jobs` 记录（UUID v7、kind、target、status、progress、message、params 脱敏、error、created_by、lease_expires_at、idempotency_key 等）；终态保留 30 天、日志 14 天（可配置，单 Job 2 MiB/5000 行截断）。
- **状态机**：`queued → running → succeeded|failed|cancelled`，支持 `cancelling` 与 `reconciling`（Server 超时/断连/重启无法确认时进入对账，而非直接失败）；每次执行生成唯一 `operation_id` + 高熵/单调 `fencing_token`；Agent 持久化最小操作日志（`/var/lib/rspanel/agent/operations/<id>.json`，root 0600）支持重连 `operations.status/list` 对账，拒绝旧 token（`stale_operation`）；非幂等操作禁止自动重放，重试生成新 attempt/新 Job（由模块定义）。
- **接口语义**：创建类变更同步完成则 200/201/204；耗时操作返回 `202 Accepted` + Job 对象与 `Location`；统一 `GET /jobs`、`GET /jobs/{id}`、`POST /jobs/{id}/cancel`、`GET /jobs/{id}/logs`；支持 `Idempotency-Key`（24h，同键同响应/Job）。
- **调度**：server 进程内 `JobScheduler`（tokio）按 `host_id` 队列/目标串行锁与全局/主机 kind 并发限额从 DB 领取 queued 任务（单主机离线暂停或快速失败，不影响其他主机）；Job 含 `host_id`；执行器按 kind 注册，调用目标 Agent RPC/流（本地 UDS 或 Gateway）；进度/日志批量写库 + 发布带 `host_id` 的 EventBus；v0.1 单 server 实例（DB/文件锁防止多实例）。
- **EventBus 与 SSE**：领域事件经 tokio broadcast 分发；浏览器通过 `GET /api/v1/events?topics=...&host_id=...` 订阅（统一信封 `{topic,type,ts,payload}`；主题 `host`、类型 `host.metrics` 等，宿主 payload 含 `host_id`），网关按权限/主机范围/资源归属过滤，有界队列、心跳、`Last-Event-ID` 短时重放；慢消费者丢弃可合并事件或断开。`/readyz` 只表示控制面就绪，单主机离线返回带 `host_id` 的 `503 host_offline` 不影响其他主机。
- **终端**：不使用 SSE，采用 WebSocket 双向原始字节 + JSON 控制帧；Agent 事件通过 `/events/v1` SSE 推送 server；文件内容通过 UDS HTTP 流式接口。
- **可靠边界**：Job 终态/关键业务状态以数据库为准；SSE/事件仅低延迟通知，断线后客户端重新查询 REST；Agent 侧不持久化业务 Job 状态。

## 后果

### 正面

- 请求快速返回、长操作可观察/可取消，前端体验一致；任务与审计/日志/权限模型统一。
- 重启恢复策略清晰；并发限额避免 apt/docker 等重操作互相干扰。
- EventBus/SSE 统一替代多套轮询，Agent 事件与浏览器事件职责明确。

### 代价/风险

- Job 调度、取消、恢复、日志批量写库需要完善测试；单进程调度不支持多 server 实例（v0.1 明确限制）。
- SSE 依赖反向代理禁用缓冲与长连接；事件不保证投递（需客户端兜底查询），慢消费者处理需测试。
- 进度/日志写库可能带来 SQLite 写压力，需批量与上限控制。

### 缓解

- 统一测试矩阵（状态机/取消/租约恢复/并发限额/幂等/日志截断/SSE 重连/权限过滤）。
- 事件合并/批写/有界队列；清理任务分批；性能基准覆盖。
- 文档明确单实例约束与未来多实例（DB 锁/分布式事件总线）演进路径。

## 备选方案

| 方案 | 放弃原因 |
|------|----------|
| 同步接口直接执行耗时操作 | 连接超时/无进度/不可取消；反向代理与浏览器体验差 |
| 引入外部消息队列（Redis/RabbitMQ） | 增加部署依赖；单机场景过重，SQLite/进程内队列足够 v0.1 |
| 前端全靠轮询 | 监控/日志/任务进度体验差、服务器压力大；SSE 更轻量 |
| 全 WebSocket（含事件/任务） | 实现/代理/调试成本高；SSE 单向通知足矣，WS 专注终端 |

## 验证

- 自动测试/检查：Job 状态机/取消/恢复/并发/幂等/日志截断测试；EventBus/SSE 权限过滤/心跳/重放/慢消费者测试；假 Agent 超时/断连/失败映射测试。
- 手工/跨平台待验证项：Caddy/Nginx 反代 SSE 长连接稳定性；多标签页 SSE 连接与断线重连体验。
