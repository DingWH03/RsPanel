# 审计与告警模块（audit-alerts）

> 实现状态（v0.1.0 未发布）：已实现审计记录/查询/CSV/NDJSON 导出与 SQL 保留清理（后台任务）、告警规则/通道 CRUD 与加密凭据、四类规则后台评估（持续窗口/冷却/恢复/去重/确认/手动关闭抑制）、SSE `alerts`/`security`、SMTP/Webhook 投递（HMAC/重试 5 次/SSRF/DNS 固定）、测试发送、事件详情/投递/确认/关闭 API 与前端页面；更多通道/静默/分组留待 v0.2+。

## 1. 职责与边界

- **审计**：统一收集并持久化操作审计（见各模块审计动作），提供查询、筛选、详情、导出与保留清理；保证脱敏与追加写。
- **告警**：管理告警规则、评估指标/事件条件、生成告警事件、按冷却去重、通过通道（SMTP/Webhook）投递并记录结果；提供测试发送、通道验证与活跃告警展示。
- **不负责**：统一日志中心与原始日志固定盘归档/查询（面板/服务/站点/容器原始日志见 [logging.md](logging.md)）；本模块仅保留少量结构化操作审计、告警事件与投递记录在元数据库，不保存原始系统/容器/站点日志。外部 Prometheus/Alertmanager 兼容接口（后续）、短信/钉钉/企微等通道（可通过插件或后续通道扩展）不在范围内。

## 2. 审计设计

### 2.1 记录模型

- 表 `audit_logs`（见 [data-model.md](../data-model.md) §3.3）；由 server 统一 `AuditService::record(entry)` 写入。
- 字段：`ts`、`host_id`（目标主机可空/系统事件）、`actor_type`（`user`/`api_token`/`plugin`/`system`）、`actor_id`、`actor_name`、`action`、`resource_type`、`resource_id`、`result`（success/failure/denied）、`error_code`、`source_ip`、`request_id`、`job_id`、`detail_json`（脱敏）。
- **动作命名**：`<resource>.<action>`（如 `auth.login`、`sites.apply`、`files.write`、`containers.remove`、`plugins.grant`）；结果由 `result` 字段表示，不拼进 action。
- **脱敏**：统一脱敏器按字段名/显式标记替换（password/token/secret/private_key/authorization/cookie 等）为 `[REDACTED]`；审计详情只存必要摘要（参数白名单、变更前后摘要、路径截断、错误码），不存完整请求体/文件内容/终端输入。
- **写入一致性**：关键安全/变更操作的审计与业务数据在同一个数据库事务；无法同事务的（如 Agent 外部副作用）在业务成功/失败后立即写审计，失败重试/告警日志。审计写入失败时，关键操作（认证、权限、敏感揭示、宿主变更）按 fail-closed 处理并记录错误日志。
- **追加写**：仓储层不提供更新/删除单条 API；仅保留清理任务按 `ts` 分批删除过期记录。审计转发 syslog/对象存储与哈希链/tamper-evident 列入 roadmap v0.3 后续（v0.1 不实现）。
- **保留**：默认 180 天（`settings` 可配置，最小 7 天）；清理 Job 分批删除并记录清理日志（审计 `system.audit_prune`）。

### 2.2 查询与导出 API

| 方法与路径 | 权限 | 说明 |
|------------|------|------|
| `GET /api/v1/audit-logs` | `audit:read` | 过滤：`host_id`、`from/to`、`actor_type/actor_id`、`action`、`resource_type/resource_id`、`result`、`request_id`、`job_id`、`q`（有限字段搜索）；按用户主机范围过滤；游标分页（`id`/时间倒序）；默认 20，最大 100 |
| `GET /api/v1/audit-logs/{id}` | `audit:read` | 单条详情（脱敏后的 `detail_json`，含 `host_id`） |
| `POST /api/v1/audit-logs/export` | `audit:read` | 流式导出 CSV/NDJSON（带同一过滤条件与主机范围）；单次上限 100,000 行 / 100 MiB，超出返回 `413 payload_too_large` 并要求缩小筛选；导出动作本身写审计 |

- 查询必须命中索引/时间范围限制：默认最近 30 天；更大范围要求显式 `from/to` 并限制跨度（如 ≤ 1 年）与行数上限。
- 审计不可通过 API 修改/删除。

## 3. 告警设计

### 3.1 规则类型

| `kind` | 目标/参数（`target_json`） | 评估方式 |
|--------|----------------------------|----------|
| `metric_threshold` | `{ metric, dimension?, operator: ">"|">="|"<"|"<=", threshold, duration_secs }` | 基于按 `host_id` 过滤的 `metric_rollups`/内存实时指标；条件持续满足 `duration_secs` 才触发；数据断档 > 阈值窗口时跳过并标 unknown |
| `event` | `{ event_type, count?, window_secs? }` | 订阅事件总线（如登录失败 `auth.login.failure`、服务异常等）；计数窗口达到阈值触发 |
| `cert_expiry` | `{ days_before: 7|14|30 }` | 按主机扫描 `certificates.not_after` 生成/更新提醒事件 |
| `agent_offline` | `{ after_secs }` | 按主机心跳/连接状态评估（v0.1 `local`；多机每台主机独立判定与告警） |

- 规则包含：名称、严重级别（info/warning/critical）、启用、通道 ID 列表、冷却时间（秒）、**主机选择器**（`all` / `host:<id>` / `group:<id>`，v0.1 默认 `host:local`）；静默期/维护窗口属 v0.2+ 规划。
- 规则变更写审计；触发条件建议提供“测试规则”预检（v0.1 可展示最近评估值）。

### 3.2 评估与事件生命周期

```mermaid
stateDiagram-v2
    [*] --> active: 条件满足持续窗口
    active --> active: 冷却后再次满足（减少通知/计数）
    active --> resolved: 条件恢复（或手动关闭）
    resolved --> [*]
    active --> acknowledged: 用户确认（可选）
    acknowledged --> resolved: 条件恢复
```

- 评估器：server 后台 tokio 任务，每 15 秒（可配置）评估启用规则；指标查询批量执行避免 N+1；规则状态（窗口/上次触发）保存在内存中，重启后从当前数据重新建立（延迟触发可接受）。
- 去重指纹：`fingerprint = hash(rule_id + host_id + target)`（必须包含主机维度，避免多主机合并误去重）；同指纹在 active 期间更新 `last_notified_at`/`notify_count`，仅按冷却时间重复通知；`resolved` 可发送恢复通知（规则可配置，默认发送）。
- 告警事件写 `alert_events`（含 `host_id`，全局事件可空）并广播 SSE `alerts` topic（payload 含 `host_id`）：`alert.triggered` / `alert.resolved` / `alert.delivery`；界面活跃告警列表 + 历史支持按主机过滤。
- 手动确认/关闭：需要 `alerts:manage`；确认仅改变状态，不修改规则。

### 3.3 通知通道

#### SMTP

- 配置（`config_json` + `config_secret_id`）：`host, port, security: none|starttls|tls, username?, from, to[]`；密码存 `secrets`（`config_secret_id`），DTO 只返回 `has_password`。证书校验默认开启（`danger_accept_invalid_certs` 不允许/或需显式危险选项并警告，v0.1 默认严格）。
- 发送：Rust SMTP 客户端/lettre（TLS rustls），主题/正文模板（中英文按设置），超时 10s，重试；`test` 接口发送测试邮件。

#### Webhook

- 配置：`url`（必须 https，允许内网 http 需显式 `allow_insecure_http` 并警告——避免 SSRF/明文；v0.1 默认仅 https 或允许 http 仅限回环/内网配置项）、`secret`（HMAC-SHA256 签名，存 secrets）、`headers`（键值白名单，不含 hop-by-hop/危险头）。
- 请求：`POST` JSON `{ "event": "alert", "rule", "event_id", "severity", "status", "title", "summary", "ts", ... }`；头 `X-Rspanel-Event`、`X-Rspanel-Signature: sha256=...`（时间戳+body 的 HMAC，防重放可选）。
- 安全：限制目标地址（禁止 169.254.169.254 等元数据地址、可配置回环/内网白名单；默认禁止访问面板自身管理端口）；解析后连接校验（防 DNS rebinding）；响应大小/timeout 限制；不跟随重定向（或限制）。
- 投递：`alert_deliveries` 记录每次尝试（attempt、状态、HTTP 状态/错误摘要截断）；指数退避重试（如 30s、2m、10m，最多 5 次）；同一事件多通道串行发送（单通道失败不影响其他通道）；通道禁用后跳过；通知正文包含主机名/`host_id`（若适用）。

### 3.4 API 与事件

| 方法与路径 | 权限 | 说明 |
|------------|------|------|
| `GET /api/v1/alert-rules` / `POST` / `PATCH /{id}` / `DELETE /{id}` | `alerts:read` / `alerts:manage` | 规则管理（含 `host_selector`；校验主机范围授权） |
| `GET /api/v1/alert-channels` / `POST` / `PATCH /{id}` / `DELETE /{id}` | `alerts:read` / `alerts:manage` | 通道管理（敏感字段只写不读） |
| `POST /api/v1/alert-channels/{id}/test` | `alerts:manage` | 同步发送测试通知并返回结构化结果（超时/失败返回错误码；写审计） |
| `GET /api/v1/alert-events?status=&severity=&host_id=&from=&to=` | `alerts:read` | 告警事件列表（按用户主机范围过滤；游标分页） |
| `GET /api/v1/alert-events/{id}` | `alerts:read` | 详情 + 投递记录 |
| `POST /api/v1/alert-events/{id}/ack` / `resolve` | `alerts:manage` | 确认/手动关闭 |
| `GET /api/v1/alert-deliveries?event_id=` | `alerts:read` | 投递记录 |

- SSE `alerts` topic：`alert.triggered`、`alert.resolved`、`alert.delivery`（payload 含 event id、`host_id`、rule、severity、status、ts；不含通道密钥；按主机范围过滤）。
- 审计动作：`alert_rules.create/update/delete`、`alert_channels.create/update/delete/test`、`alert_events.ack/resolve`。

## 4. 权限与安全

- 审计读取 `audit:read`；告警读取 `alerts:read`，配置/变更 `alerts:manage`。
- 通知通道凭据加密存储且不回显（`has_password`/`has_secret`）；测试发送结果与投递错误可能包含服务端响应片段，需截断脱敏。
- Webhook SSRF 防护：仅允许 https/http 显式配置；禁止元数据/链路本地/未指定地址（可配置拒绝列表）；连接前解析并检查所有 A/AAAA 记录；不自动跟随重定向；响应体读取上限；超时与重试策略固定。
- 规则表达式不使用任意代码/脚本；仅结构化阈值/操作符白名单。
- 告警正文模板变量只允许白名单字段，转义/长度限制，防注入到 Markdown/HTML（邮件正文按纯文本或简单 HTML 转义）。

## 5. 异常与边界

- SMTP 认证失败/TLS 失败/超时：记录投递失败并重试/标记；不阻塞评估器；通道状态可在 UI 显示最近错误。
- Webhook 4xx（除 429）通常不重试或按配置有限重试；5xx/网络错误重试；响应体超限截断。
- 指标数据不足/服务重启：规则评估等待窗口/数据可靠后再触发，不因缺失数据误报。
- 大量审计/告警数据：索引与时间范围限制、分页；清理分批；导出大小限制防止内存/磁盘问题。
- 审计写失败：关键操作 fail-closed；记录结构化错误日志并触发内部告警（若可用）。

## 6. v0.1 验收要点

- 各模块关键操作都有审计记录且脱敏正确（敏感值不出现）；查询过滤/分页/导出与保留清理测试通过。
- 四类告警规则评估、持续窗口、冷却/去重（指纹含 `host_id`）、恢复通知测试；SMTP 与 Webhook（含 HMAC 签名/重试/失败记录/SSRF 防护）集成测试；多机（M7/M8）每主机离线与主机选择器测试。
- 权限/审计/确认字段与通道凭据不回显测试通过；告警事件 SSE 端到端验证。
- 规则/通道配置校验（非法 URL、危险地址、非法阈值、超长模板）测试通过。

## 7. 后续规划

- 更多通知通道（钉钉/企微/Telegram/自建 Webhook 模板等，优先插件方式）、告警静默期/维护窗口/分组聚合、升级为外部通知平台集成、审计转发 syslog/对象存储、审计哈希链/tamper-evident、Prometheus 指标导出（v0.3）。
