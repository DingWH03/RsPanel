# 浏览器 API 约定

本文定义 `rspanel-server` 对外 HTTP API 的统一约定。各模块文档列出资源路径、权限与事件；完整机器可读定义由实现阶段通过 `rspanel-ctl export-openapi` 导出的 OpenAPI 3.1 文档提供（计划路径：`docs/api/openapi.json`，由 `rspanel-proto` 的 `utoipa` schema 生成，CI 检查与代码一致）。前端 TypeScript 类型由该 OpenAPI 生成，禁止手改。

## 1. 基础

- Base URL：`/api/v1`（下文路径省略该前缀，如 `GET /hosts/local/overview` 即 `/api/v1/hosts/local/overview`）。
- 编码：请求/响应 `application/json; charset=utf-8`；错误 `application/problem+json`；文件内容按内容类型流式传输。
- 时间：RFC 3339 UTC 字符串（毫秒精度，如 `2026-12-29T12:00:00.000Z`）；请求参数接受 RFC 3339。
- ID：UUID v7 字符串。
- 健康检查：`GET /healthz`（进程存活，无认证、无敏感信息）；`GET /readyz`（数据库 + Agent 就绪状态，无敏感细节；未就绪返回 503）。
- 版本：`/api/v1` 内向后兼容增量；破坏性变更新增 `/api/v2` 并保留弃用周期。弃用响应头 `Deprecation`/`Sunset`（后续约定）。

## 2. 认证与授权

| 方式 | 说明 | CSRF |
|------|------|------|
| 会话 Cookie | 登录/初始化后设置 `rspanel_session`（HttpOnly、SameSite=Strict、Path=/、按配置 Secure）；浏览器自动携带 | 非安全方法必须带 `X-Rspanel-CSRF` |
| API Token | `Authorization: Bearer rsp_<token_id>_<secret>`；权限 = 用户权限 ∩ token scopes | 不需要 |

- 获取 CSRF token：`GET /api/v1/auth/csrf` 返回当前会话的 CSRF token（不缓存）。
- 认证失败：`401 unauthorized`；权限不足：`403 forbidden`；未初始化访问受保护接口：`401`（或按初始化状态引导到 setup）。
- 每个端点声明所需权限（权限列表见 [users-rbac.md](../modules/users-rbac.md)）；服务层再做资源级检查。前端隐藏不代替后端校验。
- 会话端点：`POST /auth/setup`、`POST /auth/login`、`POST /auth/logout`、`GET /auth/me`、`GET /auth/csrf`、`POST /auth/password`、`POST /auth/totp/*`。

## 3. 响应与错误（RFC 9457 Problem Details）

错误响应示例：

```json
{
  "type": "https://rspanel.dev/problems/validation-failed",
  "title": "Request validation failed",
  "status": 422,
  "detail": "One or more fields are invalid",
  "code": "validation_failed",
  "request_id": "0190f3c4-7b1e-7d2a-9a3e-2f6b8c1d4e5f",
  "errors": [
    { "field": "domains[0]", "code": "invalid_domain", "message": "invalid domain name" }
  ]
}
```

- `type` 使用稳定 URI（`https://rspanel.dev/problems/<slug>`）；`code` 是前端本地化与 SDK 判断的稳定标识。
- `detail` 面向调用者且不得泄露内部路径、SQL、密钥或堆栈；`request_id` 始终提供（同时出现在响应头 `X-Request-Id`）。

### 3.1 通用错误码

| HTTP | `code` | 说明 |
|------|--------|------|
| 400 | `bad_request` / `invalid_argument` | 请求格式或参数错误 |
| 401 | `unauthorized` / `session_expired` / `invalid_token` | 未认证/会话过期/Token 无效 |
| 403 | `forbidden` / `csrf_invalid` / `origin_mismatch` | 权限不足/CSRF/来源校验失败 |
| 404 | `not_found` | 资源不存在 |
| 405 | `method_not_allowed` | 方法不支持 |
| 409 | `conflict` / `operation_conflict` / `already_initialized` / `already_exists` | 状态/幂等冲突 |
| 413 | `payload_too_large` | 请求体/上传超限 |
| 415 | `unsupported_media_type` | 媒体类型不支持 |
| 422 | `validation_failed` / `config_validation_failed` / `apply_failed_rolled_back` | 校验失败/配置应用失败（后者可能来自 Agent） |
| 429 | `rate_limited` | 限流，附 `Retry-After` |
| 500 | `internal_error` | 内部错误（仅记录 request_id） |
| 503 | `agent_unavailable` / `database_unavailable` / `not_ready` | 依赖不可用 |
| 504 | `agent_timeout` | Agent 调用超时 |
| 507 | `insufficient_storage` | 磁盘/配额不足 |

模块可增加领域错误码（模块文档列出），但必须保持稳定的 `snake_case` 与对应 HTTP 状态。

## 4. 分页、过滤与排序

- 列表响应：`{ "items": [...], "next_cursor": "..." | null }`；请求 `?limit=20&cursor=...`，`limit` 默认 20、最大 100。
- 过滤/排序参数按模块白名单定义；非法参数返回 `400 invalid_argument`。
- 不透明 cursor 由服务端编码（通常为时间+ID），客户端不得解析或构造；篡改返回 `400`。
- 大数据量列表（审计、文件、日志）强制分页；禁止返回无界列表。

## 5. 变更操作、幂等与异步 Job

- 同步变更：校验并完成后返回 `200`/`201`（带资源）或 `204`。
- 耗时/外部副作用操作：返回 `202 Accepted` + Job 对象，并设置 `Location: /api/v1/jobs/{id}`；响应体示例：

```json
{
  "id": "0190f3c4-7b1e-7d2a-9a3e-2f6b8c1d4e5f",
  "kind": "sites.apply",
  "status": "queued",
  "target_type": "site",
  "target_id": "0190f3c4-...",
  "progress": null,
  "created_at": "2026-12-29T12:00:00.000Z"
}
```

- Job 端点（所有模块共用）：`GET /jobs`、`GET /jobs/{id}`、`POST /jobs/{id}/cancel`、`GET /jobs/{id}/logs`（游标分页；或通过 SSE `job` 主题实时订阅）。
- 幂等：POST 可带 `Idempotency-Key`（≤128 字符）；同一用户 + 路由 + key 在 24h 内返回首次响应（对于 202 Job 返回同一 Job）；请求体不同则返回 `409 idempotency_conflict`。
- 危险操作确认：删除数据、修改 SSH/防火墙、卸载应用等要求请求体携带显式确认字段（如 `confirm_name` 或 `confirm: true`），缺失返回 `400`/`422`，不依赖前端弹窗。

## 6. 实时协议

- SSE：`GET /api/v1/events?topics=...`（`text/event-stream`）；事件信封 `{topic,type,ts,payload}`；详见 [protocols.md](../protocols.md) §3.1。
- WebSocket：`GET /api/v1/ws/terminal/{session_id}`；二进制 PTY + 文本控制帧；详见 [protocols.md](../protocols.md) §3.2。
- 认证：两者均使用同源会话 Cookie 并校验 `Origin`；不使用 URL 长期 token。

## 7. OpenAPI 与代码生成

- 权威定义：`rspanel-proto` 中的 `utoipa` 标注结构 + `rspanel-server` 路由注册。
- 导出：`rspanel-ctl export-openapi --output docs/api/openapi.json`（实现阶段提供，CI 校验无漂移）。
- 前端生成：`web/scripts/generate-api.mjs` 从 `docs/api/openapi.json` 生成 `web/src/api/generated/`（类型与可选的 openapi-fetch 客户端）；生成文件不手改。
- 文档同步：新增/修改端点时同步模块文档中的接口表与本文约定；契约测试验证 `docs/api/openapi.json` 与 `utoipa` 生成结果一致。

## 8. 端点总览（按模块的权威列表见模块文档）

| 前缀/资源 | 模块文档 |
|-----------|----------|
| `/auth/*`、`/users`、`/roles`、`/tokens`、`/sessions` | [users-rbac.md](../modules/users-rbac.md) |
| `/hosts/local/*`（overview、metrics、processes、services） | [host-monitoring.md](../modules/host-monitoring.md) |
| `/terminal/*`、`/files/*` | [terminal-files.md](../modules/terminal-files.md) |
| `/sites`、`/certificates` | [sites-proxy.md](../modules/sites-proxy.md) |
| `/database-instances`、数据库/账号子资源 | [databases.md](../modules/databases.md) |
| `/containers/*`、`/stacks`、`/app-store/*` | [containers-apps.md](../modules/containers-apps.md) |
| `/security/*`（firewall、ssh、fail2ban、baseline） | [security-firewall.md](../modules/security-firewall.md) |
| `/audit-logs`、`/alerts/*`、`/alert-channels`、`/alert-rules` | [audit-alerts.md](../modules/audit-alerts.md) |
| `/plugins/*` | [plugin-system.md](../modules/plugin-system.md) |
| `/jobs/*`、`/events`、`/settings`、`/system/*` | [server-api.md](../modules/server-api.md) |
