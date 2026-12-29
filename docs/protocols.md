# rspanel 协议参考

本文定义 rspanel 的线协议与接口边界：浏览器 HTTP API 约定（详见 [api/README.md](api/README.md)）、浏览器实时协议（SSE / WebSocket）、Server↔Agent 协议（UDS HTTP / JSON-RPC / SSE / WS / 文件流）以及插件 host ABI 边界。协议变更必须同步本文与相关 ADR，并通过契约测试。

## 1. 通用约定

| 项目 | 约定 |
|------|------|
| 传输编码 | HTTP 层 UTF-8 JSON；时间戳为 UTC RFC 3339 字符串（毫秒精度）；持久化时间为 UTC epoch 毫秒 |
| ID | UUID v7 小写带连字符字符串（时间有序，便于索引与分页） |
| 版本 | 浏览器 API 路径 `/api/v1`；Agent 协议 `v1`（路径 `/rpc/v1`、`/events/v1` 等 + 健康检查声明）；插件 ABI 主版本 `1` |
| 错误 | 浏览器 API 使用 RFC 9457 Problem Details；Agent JSON-RPC 使用 JSON-RPC 错误对象 + 稳定 `data.code` |
| 分页 | 游标分页：查询参数 `limit`（默认 20，最大 100）+ `cursor`（不透明字符串，通常为上一页末项 ID/时间组合）；响应 `{ "items": [...], "next_cursor": "..." }` |
| 时间/排序 | 列表默认按创建时间倒序（或模块定义）；排序字段必须白名单 |
| 幂等 | 变更型 POST 可选 `Idempotency-Key` 头；同一用户作用域 24 小时内重放返回首次结果（见 API 文档） |
| 字符集与大小 | 请求体默认上限 1 MiB（文件上传/模板等独立路由除外）；字符串长度与数组长度在 DTO 校验中限制 |
| 安全传输 | 生产环境必须经 HTTPS 反向代理；server 默认仅监听回环 |

## 2. 浏览器 HTTP API 约定

完整约定与错误码见 [api/README.md](api/README.md)，此处仅摘录协议要点：

- 认证：会话 Cookie（`rspanel_session`，HttpOnly/SameSite=Strict，按配置 Secure）或 `Authorization: Bearer rsp_<id>_<secret>`。
- CSRF：Cookie 认证的非安全方法必须携带 `X-Rspanel-CSRF`；Bearer Token 不需要。
- 异步操作：返回 `202 Accepted`，响应体为 Job 对象并带 `Location: /api/v1/jobs/{id}`；客户端订阅 SSE 或轮询 `GET /api/v1/jobs/{id}`。
- 幂等键与 `request_id`：响应头 `X-Request-Id` 回显；Problem Details 中包含 `request_id`。

## 3. 浏览器实时协议

### 3.1 SSE：`GET /api/v1/events`

用于服务器到浏览器的单向通知：Job 进度/日志、主机实时指标、告警事件、资源状态变化、插件通知等。浏览器原生 `EventSource` 可携带同源 Cookie。

**连接与订阅**

- 查询参数：`topics`（逗号分隔，如 `job,host:metrics,alerts`；缺省为按用户权限过滤的全部默认主题；`*` 表示已授权全部主题，服务端逐主题校验权限）。
- 认证：会话 Cookie（校验同源 Origin）；不支持长期 token 置于 URL。
- 响应：`Content-Type: text/event-stream; charset=utf-8`、`Cache-Control: no-cache`、`X-Accel-Buffering: no`（提示反向代理禁用缓冲）。
- 心跳：每 15 秒发送注释行 `: ping`；空闲超过 90 秒服务端关闭连接，客户端自动重连。

**事件格式**

```text
id: 1714383189123-42
event: message
data: {"topic":"job","type":"job.progress","ts":1714383189123,"payload":{"job_id":"0190...","progress":42,"message":"validating config"}}

```

- `id`：连接内单调序号（`<epoch_ms>-<seq>`），用于 `Last-Event-ID` 短时重放（内存保留最近 5 分钟、有界条数；重放不可得时客户端通过 REST 重新拉取）。
- `data` 统一信封：`{ "topic": string, "type": string, "ts": i64, "payload": object }`；浏览器以 `event: message` 统一接收后按 `type` 分发（避免动态事件名带来的监听器管理复杂度）。
- 权限：连接时按 `topics` 与用户权限过滤；无权限主题静默不订阅并记录一次日志（不返回错误中断连接）。Job 主题只推送当前用户有权查看的 Job（按权限或归属）。
- 慢消费者：每连接有界队列（如 512 条）；溢出时丢弃可合并事件（指标/日志行）并发送 `{"type":"stream.overflow"}`，严重时断开连接由客户端重连并以 REST 兜底。
- 事件目录（v0.1，按模块扩展；`payload` 详细字段在各模块文档列出）：

| topic | type 示例 | 说明 |
|-------|-----------|------|
| `job` | `job.created` / `job.progress` / `job.log` / `job.finished` | 任务状态与日志行（`log` 的 `payload` 含 `seq,stream,line`） |
| `host` | `host.metrics` / `host.agent_status` | 1 秒/批量指标采样、Agent 在线状态 |
| `alerts` | `alert.triggered` / `alert.resolved` / `alert.delivery` | 告警触发、恢复与通知投递结果 |
| `resources` | `site.status` / `database.status` / `container.status` / `cert.expiring` | 资源摘要状态变化（低频） |
| `plugins` | `plugin.status` / `plugin.notification` | 插件启停、插件向 UI 推送的通知 |
| `system` | `system.bootstrap_required` / `system.settings_changed` | 初始化状态与全局设置变更 |

### 3.2 WebSocket：`GET /api/v1/ws/terminal/{session_id}`

用于浏览器与终端会话的双向字节流（基于已通过 REST 创建的 terminal session）。

- 握手：校验会话 Cookie、`Origin` 同源、终端 session 存在且属于当前用户/有权访问；失败返回 HTTP 状态码（不升级）。
- 帧约定：
  - **二进制帧**：原始 PTY 字节流（浏览器 → 服务端为 stdin；服务端 → 浏览器为 stdout/stderr 合并流），不做二次编码。
  - **文本帧（JSON）**：控制消息 `{ "type": "resize", "cols": 120, "rows": 32 }`、`{ "type": "ping" }` / `{ "type": "pong" }`、`{ "type": "exit", "code": 0 }`、`{ "type": "error", "code": "...", "message": "..." }`。
- 限制：单帧二进制 ≤ 64 KiB（server 分片转发）；终端输出背压通过暂停读取实现；空闲（无输入输出/心跳）30 分钟断开（可配置）；最大会话时长 8 小时。
- 重连语义：连接断开即结束会话（v0.1 不支持“附着到已存在会话”）；浏览器可重新创建新会话；如需短时重连回放，Agent 保留最近输出环形缓冲并通过 `terminal.attach` 支持（v0.2 评估）。

## 4. Server ↔ Agent 协议（v1）

### 4.1 传输与认证

- 传输：Unix Domain Socket `/run/rspanel/agent.sock` 上的 HTTP/1.1。
- 目录权限 `/run/rspanel`：`0750 root:rspanel`；socket 文件：`0660 root:rspanel`（由 Agent 创建，umask 限制）。
- 认证与授权：Agent 接受连接时读取 `SO_PEERCRED`，仅允许 UID 等于 `rspanel` 服务用户（可在 `/etc/rspanel/agent.toml` 显式配置 `allowed_uid`）；不依赖网络隔离。Agent 不监听任何 TCP 端口。
- 所有请求带 `X-Request-Id`（与 server 入口 request_id 一致）与 JSON-RPC `meta` 审计上下文；Agent 只写结构化日志（journald），不把审计写业务库。
- 超时/上限：请求体默认 ≤ 1 MiB（文件流接口除外）；单次响应默认 ≤ 8 MiB（大列表走分页/流）；并发连接有限制。

### 4.2 健康检查与版本协商

`GET /health/v1`（无需 JSON-RPC，返回 JSON）：

```json
{
  "protocol": "v1",
  "agent_version": "0.1.0",
  "host_id": "local",
  "boot_id": "b1f0...",
  "capabilities": {
    "systemd": true,
    "pkg": { "manager": "apt", "version": "2.6" },
    "web_server": { "kind": "openresty", "installed": true, "version": "1.25" },
    "container": { "engine": "docker", "installed": true },
    "firewall": { "backend": "ufw", "active": true },
    "sites": { "supports_rollback": true },
    "plugins_abi": 1
  }
}
```

- 服务器发现能力缺失（如未安装 Docker、无受支持防火墙后端）时在 UI 展示引导/禁用操作，调用对应方法返回 `not_supported`。
- `protocol` 主版本不匹配：server 拒绝调用并标记 Agent 版本不兼容；错误 `protocol_mismatch`。

### 4.3 一元 RPC：`POST /rpc/v1`

请求（JSON-RPC 2.0 + `meta`）：

```json
{
  "jsonrpc": "2.0",
  "id": "0190f3c4-7b1e-7d2a-9a3e-2f6b8c1d4e5f",
  "method": "sites.apply",
  "params": { "site_id": "...", "config": { }, "expected_version": 3 },
  "meta": {
    "request_id": "0190f3c4-7b1e-7d2a-9a3e-2f6b8c1d4e5f",
    "actor": { "kind": "user", "id": "...", "username": "admin" },
    "job_id": "0190f3c4-..."
  }
}
```

响应成功：`{ "jsonrpc":"2.0", "id":"...", "result": { ... } }`；
失败：`{ "jsonrpc":"2.0", "id":"...", "error": { "code": -32010, "message":"...", "data": { "code":"config_validation_failed", "details": { ... } } } }`。

**约定**：

- `id` 为字符串 UUID；`params` 永远是对象（无参数传 `{}`）；`result` 永远是对象。
- `meta` 为 server 生成的追踪/审计上下文，Agent 不信任其中的权限声明（鉴权已在 server 完成，Agent 只做参数/目标安全校验）。
- 方法命名：`<namespace>.<action>`（如 `host.metrics.snapshot`、`fs.list`、`terminal.open`）。未知方法返回 JSON-RPC `-32601`；参数 schema 不合法返回 `-32602` 且 `data.code = "invalid_argument"`。

**标准错误码（`error.data.code`）**

| code | JSON-RPC code | 含义 |
|------|---------------|------|
| `invalid_argument` | -32602 | 参数校验失败（`details.field` 可定位） |
| `not_found` | -32004 | 目标资源/路径不存在 |
| `already_exists` | -32009 | 目标已存在 |
| `permission_denied` | -32003 | 操作或路径被安全策略拒绝 |
| `path_outside_scope` | -32003 | 路径越界/符号链接逃逸 |
| `operation_conflict` | -32009 | 状态冲突（如已有进行中的操作） |
| `config_validation_failed` | -32010 | 待应用配置校验失败（Nginx/sshd 等） |
| `apply_failed_rolled_back` | -32011 | 应用失败并已回滚 |
| `dependency_missing` | -32012 | 缺少依赖（包/服务/引擎未安装） |
| `not_supported` | -32013 | 宿主不支持该能力/发行版/后端 |
| `timeout` | -32014 | 操作超时 |
| `cancelled` | -32015 | 操作被取消 |
| `internal` | -32603 | 内部错误（不暴露细节，记录 request_id） |

**方法命名空间与能力（v0.1 概要，参数/结果见各模块文档）**

| 命名空间 | 方法示例 | 主要模块 |
|----------|----------|----------|
| `host` | `host.info`、`host.metrics.snapshot`、`host.metrics.range`、`host.process.list`、`host.process.kill`、`host.service.list`、`host.service.action`、`host.service.logs` | [host-monitoring](modules/host-monitoring.md) |
| `pkg` | `pkg.info`、`pkg.install`、`pkg.remove`、`pkg.list_installed` | [sites](modules/sites-proxy.md) / [databases](modules/databases.md) / [security](modules/security-firewall.md) |
| `terminal` | `terminal.open`、`terminal.close`（数据流走 `/ws/v1/terminal/{id}`） | [terminal-files](modules/terminal-files.md) |
| `files` | `files.stat`、`files.list`、`files.read`、`files.write`、`files.mkdir`、`files.rename`、`files.remove`、`files.copy`、`files.chmod`、`files.archive`、`files.extract`（内容流走 `/files/v1/content`） | [terminal-files](modules/terminal-files.md) |
| `sites` | `sites.list_servers`、`sites.install_server`、`sites.apply`、`sites.remove`、`sites.logs`、`sites.cert_issue`、`sites.cert_upload`、`sites.cert_list` | [sites-proxy](modules/sites-proxy.md) |
| `databases` | `databases.capabilities`、`databases.install`、`databases.apply`、`databases.remove`、`databases.instances`、`databases.instance_action`、`databases.create_database`、`databases.create_user`、`databases.grant`、`databases.test_connection` | [databases](modules/databases.md) |
| `containers` | `containers.status`、`containers.list`、`containers.action`、`containers.logs`、`containers.stats`、`containers.images.*`、`containers.networks.*`、`containers.volumes.*`、`containers.stacks.*` | [containers-apps](modules/containers-apps.md) |
| `security` | `security.firewall.capabilities`、`security.firewall.status`、`security.firewall.apply`、`security.ssh.status`、`security.ssh.apply`、`security.ssh.confirm`、`security.fail2ban.*`、`security.baseline.check` | [security-firewall](modules/security-firewall.md) |

### 4.4 事件订阅：`GET /events/v1`

Agent → Server 的 SSE 长连接（server 作为客户端，断线自动重连）：

- 查询参数 `topics`（逗号分隔，如 `host.metrics,jobs,terminal.events`）；缺省订阅基础主题。
- 事件 `data` 为 JSON `{ "topic": "...", "type": "...", "ts": i64, "payload": { ... } }`，`id` 为 `<boot_id>-<seq>` 仅用于重连去重提示。
- Agent 不提供历史事件重放（终端/指标/Job 关键状态由 server 持久化或主动回补）；连接中断后 server 通过 RPC 补偿查询（如 Job 状态、指标范围）。
- 事件类型示例：`host.metrics`（1s 采样/批量）、`job.progress`、`job.log`、`job.finished`、`service.status`、`site.applied` 等（由执行模块发布）。

### 4.5 终端 WebSocket：`/ws/v1/terminal/{stream_id}`

Server↔Agent 之间使用同构的 WS 帧约定（二进制 = PTY 字节，文本 = 控制 JSON：`resize`、`close`、`exit`、`error`、`ping`/`pong`），由 server 透传/转换给浏览器 WS；`stream_id` 由 `terminal.open` 返回。

### 4.6 文件内容流：`/files/v1/content`

- `GET /files/v1/content?path=...&offset=...&length=...`：流式下载/分段读取（支持 `Range`）；响应含内容类型/长度/文件 ETag（mtime+size 或哈希）。
- `PUT /files/v1/content?path=...&mode=overwrite|create&expected_etag=...`：流式上传/写入（写入临时文件后原子替换）；body 大小受 `Content-Length`/配额限制，超限返回 `413`。
- 路径安全规则与 `files.*` RPC 相同；仅允许 `rspanel` 对端访问。

## 5. 插件 Host ABI 边界（v1）

插件是 WASM Component Model 组件；WIT 定义位于 `crates/rspanel-plugin/wit/`（M1 创建，当前为契约描述）。

**导出接口（插件实现）**

- `init(config: plugin-config) -> result<(), plugin-error>`：加载时初始化；不可做阻塞重活。
- `handle(request: plugin-request) -> result<plugin-response, plugin-error>`：处理前端/系统 RPC 请求（`request` 含方法名与 JSON 字符串载荷；v1 统一 JSON 字符串避免 WIT 频繁变动）。
- `on-event(event: plugin-event) -> result<(), plugin-error>`（可选）：订阅的面板事件通知。

**导入接口（宿主提供，按 manifest 权限逐项授权）**

| WIT 接口 | 能力/权限 | 说明 |
|----------|-----------|------|
| `rspanel:plugin/kv@1.0.0` | `kv` | 插件命名空间 KV 读写（配额/键长度限制） |
| `rspanel:plugin/log@1.0.0` | 默认允许 | 结构化日志（脱敏、限速） |
| `rspanel:plugin/http@1.0.0` | `http:<origin>` 或 `http:*` | 出站 HTTP（仅 allowlist 域名、HTTPS、限超时/响应大小/重定向） |
| `rspanel:plugin/notify@1.0.0` | `notify` | 发送面板通知/触发已配置通知通道 |
| `rspanel:plugin/capability@1.0.0` | `capability:<name>` | 代理调用白名单内的 Agent 能力（server 以插件身份鉴权并审计） |

**限制**：禁用 WASI 文件系统与网络；内存/燃料/时间限制见 [plugin-system.md](modules/plugin-system.md)。插件 manifest、权限、签名包格式与 UI iframe 桥在该模块文档中定义。

## 6. 版本与兼容规则

- **浏览器 API**：`/api/v1` 内只做向后兼容的增量字段；删除/改语义需新版本路径并保留弃用期；OpenAPI 文档随实现导出。
- **Agent 协议**：`v1` 内新增可选字段/方法为兼容；破坏性变更提升路径主版本并在 `/health/v1` 报告；server 与 agent 同包发布，但仍做显式检查。
- **插件 ABI**：`@1.0.0` 语义化版本；插件声明最低宿主 ABI；增加导入接口为 minor，改变签名/语义为 major；宿主支持同主版本的兼容窗口。
- **SSE/WS 事件**：新增 `type` 为兼容；载荷字段新增为兼容；已有字段不改类型/含义；前端对未知事件忽略。
