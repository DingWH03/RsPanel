# 浏览器 API 约定

本文定义 `rspanel-server` 对外 HTTP API 的统一约定。各模块文档列出资源路径、权限与事件；完整机器可读定义由实现阶段通过 `rspanel-ctl export-openapi` 导出的 OpenAPI 3.1 文档提供（计划路径：`docs/api/openapi.json`，由 `rspanel-proto` 的 `utoipa` schema 生成，CI 检查与代码一致）。前端 TypeScript 类型由 `web/scripts/generate-api.mjs` 生成到 `web/src/api/generated/`，禁止手改。

## 1. 基础与主机上下文

- Base URL：`/api/v1`（下文路径省略该前缀，如 `GET /hosts/{host_id}/overview` 即 `/api/v1/hosts/{host_id}/overview`）。
- 编码：请求/响应 `application/json; charset=utf-8`；错误 `application/problem+json`；文件内容按内容类型流式传输。
- 时间：RFC 3339 UTC 字符串（毫秒精度，如 `2026-12-29T12:00:00.000Z`）；请求参数接受 RFC 3339。
- ID：UUID v7 字符串；本地主机保留 `host_id = local`。
- **主机上下文规则**（多机扩展见 [multi-host.md](../multi-host.md) §5）：
  - 主机级 API 使用 `/hosts/{host_id}/...`（overview、metrics、processes、services、health 等）；v0.1 只有 `local`。
  - 控制面资源 API（`/sites`、`/certificates`、`/database-instances`、`/app-stacks`、`/jobs`、`/audit-logs`、`/alert-rules`、`/files/*` 等）：**创建/变更请求的 DTO 必须携带 `host_id`**（v0.1 唯一有效值 `local`）；响应资源包含 `host_id`；列表接口支持 `?host_id=` 过滤（缺省返回当前用户可见主机范围；多机前端默认传当前主机）。
  - 终端创建 `POST /terminal/sessions`、文件 API 通过请求体/query 携带 `host_id`，服务端在创建会话时绑定主机，后续 WS/流不可切换主机。
  - 所有权限检查同时校验用户/Token 的主机范围（v0.1 全为全局/`local`）；越权返回 `403 forbidden`（可返回 `404` 防枚举）。
- 健康检查：`GET /healthz`（进程存活，无认证/无敏感信息）；`GET /readyz` **仅表示控制面就绪**（配置有效、数据库迁移完成、事件总线/调度器/插件管理器运行、Gateway 配置有效若启用），不要求任何 Agent/主机在线，未就绪返回 503；主机健康通过 `GET /hosts` 摘要与 `GET /hosts/{host_id}/health` 获取。
- 版本：`/api/v1` 内向后兼容增量；破坏性变更新增 `/api/v2` 并保留弃用周期。弃用响应头 `Deprecation`/`Sunset`。

## 2. 认证与授权

| 方式 | 说明 | CSRF / 主机范围 |
|------|------|-----------------|
| 会话 Cookie | 登录/初始化后设置 `rspanel_session`（HttpOnly、SameSite=Strict、Path=/、按配置 Secure）；浏览器自动携带 | 非安全方法必须带 `X-Rspanel-CSRF`；主机范围取用户角色绑定并集 |
| API Token | `Authorization: Bearer rsp_<token_id>_<secret>`；有效权限 = 用户权限 ∩ token `scopes` ∩ token `host_scope` | 不需要；`scopes` 省略时默认只读权限集合（`*:read`），不授予写/终端/凭据揭示；`host_scope` 默认 `all` |

- 获取 CSRF token：`GET /api/v1/auth/csrf` 返回当前会话的 CSRF token（不缓存）。
- 认证失败：`401 unauthorized`；权限不足：`403 forbidden`；未初始化访问受保护接口：`401`（并按初始化状态引导到 setup）。
- 每个端点声明所需权限（权限列表见 [users-rbac.md](../modules/users-rbac.md)）；服务层再做资源/状态/主机范围检查。前端隐藏不代替后端校验。
- 会话/认证端点：`POST /auth/setup`、`POST /auth/login`、`POST /auth/logout`、`GET /auth/me`、`GET /auth/csrf`、`POST /auth/password`、`POST /auth/totp/*`。
- 主机端点（多机）：`GET /hosts`、`POST /hosts/enrollment-tokens`、`POST /hosts/enroll`（Agent 注册接口由 Gateway 暴露，不经普通 API）、`POST /hosts/{id}/approve`、`POST /hosts/{id}/disable|enable|retire`、`POST /hosts/{id}/agent-upgrade`（M7+；权限 `hosts:read`/`hosts:manage`，v0.1 仅 `hosts:read` 可查看 `local`）。

## 3. 响应与错误（RFC 9457 Problem Details）

```json
{
  "type": "https://rspanel.dev/problems/host-offline",
  "title": "Host agent is unavailable",
  "status": 503,
  "detail": "Target host agent is not connected",
  "code": "host_offline",
  "host_id": "0190f3c4-7b1e-7d2a-9a3e-2f6b8c1d4e5f",
  "request_id": "0190f3c4-7b1e-7d2a-9a3e-2f6b8c1d4e5f",
  "errors": []
}
```

- `type` 使用稳定 URI（`https://rspanel.dev/problems/<slug>`）；`code` 是前端本地化与 SDK 判断的稳定标识；`request_id` 始终提供（同时出现在响应头 `X-Request-Id`）。
- 主机相关错误（`host_offline`、`host_disabled`、`host_retired`、`agent_out_of_date`、`host_mismatch` 等）包含 `host_id` 字段。
- `detail` 面向调用者且不得泄露内部路径、SQL、密钥或堆栈；字段校验错误放 `errors[]`。

### 3.1 通用错误码（跨模块集中登记，模块可追加领域码）

| HTTP | `code` | 说明 |
|------|--------|------|
| 400 | `bad_request` / `invalid_argument` / `idempotency_conflict` | 请求格式/参数错误；同一幂等键不同请求体 |
| 401 | `unauthorized` / `session_expired` / `invalid_token` / `invalid_credentials` / `totp_required` / `invalid_totp` | 未认证/会话过期/Token 无效/登录凭据或 TOTP 错误 |
| 403 | `forbidden` / `csrf_invalid` / `origin_mismatch` / `host_mismatch` | 权限/主机范围不足、CSRF、来源或 Agent 主机身份不一致 |
| 404 | `not_found` | 资源不存在（无权访问时可用 404 防枚举） |
| 405 | `method_not_allowed` | 方法不支持 |
| 409 | `conflict` / `operation_conflict` / `already_initialized` / `already_exists` / `dependency_missing` / `agent_out_of_date` / `stale_operation` / `file_changed` / `host_disabled` / `host_retired` / `plugin_disabled` | 状态/幂等冲突、缺少依赖（如未装 Web 服务器/Docker）、Agent 版本过旧、旧围栏令牌、文件乐观锁冲突、主机状态、插件未启用 |
| 413 | `payload_too_large` | 请求体/上传超限 |
| 415 | `unsupported_media_type` | 媒体类型不支持 |
| 422 | `validation_failed` / `config_validation_failed` / `apply_failed_rolled_back` | 校验失败/配置应用失败（Agent） |
| 429 | `rate_limited` | 限流，附 `Retry-After` |
| 500 | `internal_error` | 内部错误（仅记录 request_id）；插件错误使用 `plugin_error`（HTTP 500/422 视调用语义，统一 `code`） |
| 501 | `not_supported` | 宿主不支持该能力/后端 |
| 503 | `host_offline` / `agent_unavailable` / `database_unavailable` / `not_ready` / `protocol_mismatch` | 目标主机离线/不可用（带 `host_id`）、元数据库不可用、控制面未就绪、协议不兼容 |
| 504 | `agent_timeout` / `plugin_timeout` | Agent 调用或插件执行超时 |
| 507 | `insufficient_storage` | 磁盘/配额不足 |

> 说明：`dependency_missing` 固定为 `409`（可修复的前置依赖缺失）；`not_supported` 为 `501`；主机离线一律 `503 host_offline` 并带 `host_id`；旧 `agent_unavailable` 保留为兼容别名/本地主机代理不可用码，语义同 `host_offline`。插件资源超限使用 `plugin_resource_limit`（`422` 或 `500` 统一映射，前端按 code 处理）。

## 4. 分页、过滤与排序

- 列表响应：`{ "items": [...], "next_cursor": "..." | null }`；请求 `?limit=20&cursor=...`，`limit` 默认 20、最大 100。
- 过滤/排序参数按模块白名单定义；非法参数返回 `400 invalid_argument`。
- 不透明 cursor 由服务端编码（通常为时间+ID），客户端不得解析或构造；篡改返回 `400`。
- 大数据量列表（审计、文件、日志）强制分页；禁止返回无界列表；主机作用域列表支持 `host_id` 过滤。

## 5. 变更操作、幂等与异步 Job

- 同步变更：校验并完成后返回 `200`/`201`（带资源）或 `204`。
- 耗时/外部副作用操作：返回 `202 Accepted` + Job 对象并设置 `Location: /api/v1/jobs/{id}`；响应示例包含 `host_id`、`operation_id`：

```json
{
  "id": "0190f3c4-7b1e-7d2a-9a3e-2f6b8c1d4e5f",
  "host_id": "local",
  "kind": "sites.apply",
  "status": "queued",
  "target_type": "site",
  "target_id": "0190f3c4-...",
  "progress": null,
  "created_at": "2026-12-29T12:00:00.000Z"
}
```

- Job 端点（所有模块共用）：`GET /jobs`（支持 `host_id`/`status`/`kind` 过滤）、`GET /jobs/{id}`、`POST /jobs/{id}/cancel`、`GET /jobs/{id}/logs`（游标分页；或 SSE `job` 主题）、`POST /jobs/{id}/reconcile`（M7+ 人工触发对账）；Job 状态含 `queued/running/reconciling/cancelling/succeeded/failed/cancelled`。
- 幂等：POST 可带 `Idempotency-Key`（≤128 字符）；同一用户+主机+路由+key 在 24h 内返回首次响应（对于 202 Job 返回同一 Job）；请求体不同返回 `409 idempotency_conflict`。
- 危险操作确认：删除数据、修改 SSH/防火墙、卸载应用等要求请求体携带显式确认字段（如 `confirm_name` 或 `confirm: true`），缺失返回 `400`/`422`，不依赖前端弹窗。

## 6. 实时协议

- SSE：`GET /api/v1/events?topics=...&host_id=...`（`text/event-stream`）；主题：`job`、`host`、`alerts`、`resources`、`plugins`、`system`（注意：`host` 是主题，`host.metrics` 是事件类型）；事件信封 `{topic,type,ts,payload}`，宿主相关 `payload` 含 `host_id`；按权限+主机范围过滤；详见 [protocols.md](../protocols.md) §3.1。
- WebSocket：`GET /api/v1/ws/terminal/{session_id}`；会话绑定 `host_id`；二进制 PTY + 文本控制帧；详见 [protocols.md](../protocols.md) §3.2。
- 认证：两者均使用同源会话 Cookie 并校验 `Origin`；不使用 URL 长期 token。

## 7. 插件 UI 与 OpenAPI 生成

- 插件静态 UI：`GET /plugin-ui/<plugin_id>/<version>/<path>?ticket=<ui_ticket>`（**不依赖会话 Cookie**；`POST /plugins/{id}/ui-ticket` 由已认证且有权用户申请短期 HMAC ticket，绑定 user+plugin+version+过期）；插件 RPC 仍走 `POST /api/v1/plugins/{id}/rpc`（Cookie+CSRF，带 `host_id`）。不提供 `/api/v1/plugins/{id}/ui/*` 路径。
- 权威 OpenAPI：`rspanel-proto` 的 `utoipa` 标注结构 + `rspanel-server` 路由注册。
- 导出：`rspanel-ctl export-openapi --output docs/api/openapi.json`（M1 提供，CI 校验无漂移）。
- 前端生成：`web/scripts/generate-api.mjs` 从 `docs/api/openapi.json` 生成 `web/src/api/generated/`（类型 + 可选的 openapi-fetch 客户端）；生成文件不手改，CI 校验 `--check`。
- 文档同步：新增/修改端点时同步模块文档接口表、本文约定与错误码；契约测试验证导出物与 `utoipa` 生成结果一致。

## 8. 端点总览（按模块的权威列表见模块文档）

| 前缀/资源 | 模块文档 |
|-----------|----------|
| `/auth/*`、`/users`、`/roles`、`/tokens`、`/sessions` | [users-rbac.md](../modules/users-rbac.md) |
| `/hosts`、`/hosts/{host_id}/*`（overview、metrics、processes、services、health、healthz/readyz、system） | [host-monitoring.md](../modules/host-monitoring.md) / [server-api.md](../modules/server-api.md) / [multi-host.md](../multi-host.md) |
| `/jobs/*`、`/events`、`/settings`、`/system/*` | [server-api.md](../modules/server-api.md) |
| `/terminal/*`、`/files/*`（均带 `host_id`） | [terminal-files.md](../modules/terminal-files.md) |
| `/sites`、`/certificates`（记录含 `host_id`） | [sites-proxy.md](../modules/sites-proxy.md) |
| `/database-instances`、数据库/账号子资源（含 `host_id`） | [databases.md](../modules/databases.md) |
| `/containers/*`、`/app-stacks`、`/app-store/*`（含 `host_id`；应用源同步/信任见 `app-store-repository.md`） | [containers-apps.md](../modules/containers-apps.md)、[app-store-repository.md](../app-store-repository.md) |
| `/security/*`（firewall、ssh、fail2ban、baseline；含 `host_id`） | [security-firewall.md](../modules/security-firewall.md) |
| `/audit-logs`、`/alert-rules`、`/alert-channels`、`/alert-events`、`/alert-deliveries` | [audit-alerts.md](../modules/audit-alerts.md) |
| `/plugins/*`、`/plugin-ui/*` | [plugin-system.md](../modules/plugin-system.md) |
