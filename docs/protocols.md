# RsPanel 协议参考

本文定义 RsPanel 的线协议与接口边界：浏览器 HTTP API 约定（详见 [api/README.md](api/README.md)）、浏览器实时协议（SSE / WebSocket）、Server↔Agent 协议（本地 UDS HTTP/JSON-RPC/SSE/WS/文件流，以及多机 Agent Gateway 出站 mTLS 多路复用帧）、版本协商与插件 host ABI/UI 桥。多机部署与主机生命周期详见 [multi-host.md](multi-host.md)。协议变更必须同步本文与相关 ADR，并通过契约测试。

## 1. 通用约定

| 项目 | 约定 |
|------|------|
| 传输编码 | HTTP 层 UTF-8 JSON；时间戳为 UTC RFC 3339 字符串（毫秒精度）；持久化时间为 UTC epoch 毫秒 |
| ID | UUID v7 小写带连字符字符串；本地主机保留 ID `local`；远程主机 `host_id` 由控制面生成 |
| 版本 | 浏览器 API 路径 `/api/v1`；Agent 协议 `v1`（`protocol_version` semver，如 `1.0.0`）；Gateway 帧 `ver=1`；插件 ABI 主版本 `1` |
| 主机上下文 | 宿主作用域请求/RPC/事件/Job/审计必须携带 `host_id`；Agent 校验 `host_id` 与自身身份一致（远程校验证书 SAN） |
| 错误 | 浏览器 API 使用 RFC 9457 Problem Details（可含 `host_id`）；Agent JSON-RPC 使用 JSON-RPC 错误对象 + 稳定 `data.code` |
| 分页 | 游标分页：`limit`（默认 20，最大 100）+ `cursor`（不透明）；响应 `{ "items": [...], "next_cursor": "..." }` |
| 幂等 | 变更型 POST 可选 `Idempotency-Key` 头；同一用户+主机作用域 24 小时内重放返回首次结果/Job |
| 字符集与大小 | JSON 请求体默认上限 1 MiB（文件/模板导入独立路由除外）；字符串/数组长度在 DTO 校验中限制 |

## 2. 浏览器 HTTP API 约定

完整约定与错误码见 [api/README.md](api/README.md)，要点：

- 认证：会话 Cookie（`rspanel_session`，HttpOnly/SameSite=Strict，按配置 Secure）或 `Authorization: Bearer rsp_<id>_<secret>`。
- CSRF：Cookie 认证的非安全方法必须携带 `X-Rspanel-CSRF`；Bearer Token 不需要。
- 主机上下文：主机级 API `/api/v1/hosts/{host_id}/...`；控制面资源创建/变更请求携带 `host_id`（v0.1 唯一有效值 `local`），列表支持 `?host_id=` 过滤，响应含 `host_id`。
- 异步操作：返回 `202 Accepted` + Job 对象并带 `Location: /api/v1/jobs/{id}`；Job 含 `host_id`/`operation_id`；客户端订阅 SSE 或轮询。
- 响应头 `X-Request-Id` 回显；Problem Details 含 `request_id` 与可选 `host_id`。

## 3. 浏览器实时协议

### 3.1 SSE：`GET /api/v1/events`

- 查询参数：`topics`（逗号分隔：`job`、`host`、`alerts`、`resources`、`plugins`、`system`；缺省为按用户权限过滤的默认主题；`*` 表示已授权全部主题）、`host_id`（可选，按当前主机过滤并校验主机权限）。
- 认证：会话 Cookie（校验同源 Origin）；不支持长期 token 置于 URL。
- 响应：`Content-Type: text/event-stream; charset=utf-8`、`Cache-Control: no-cache`、`X-Accel-Buffering: no`。
- 心跳：每 15 秒注释行 `: ping`；空闲超过 90 秒服务端关闭连接，客户端自动重连。
- 事件格式：`id: <epoch_ms>-<seq>`、`event: message`、`data: {"topic":"job","type":"job.progress","ts":1714383189123,"payload":{"job_id":"...","host_id":"local","progress":42,"message":"..."}}`。
  - 统一信封 `{topic,type,ts,payload}`；宿主相关事件 `payload` 必须含 `host_id`；`Last-Event-ID` 支持短时重放（内存保留最近 5 分钟、有界条数），不可重放时客户端以 REST 恢复。
- 权限过滤：连接时按主题权限与主机范围过滤 Job/资源；无权限主题静默不订阅并记录日志。
- 慢消费者：每连接有界队列（512 条）；溢出时丢弃可合并事件（指标/日志行）并发送 `{"topic":"system","type":"stream.overflow",...}`，严重时断开连接。

**主题与事件类型（v0.1，按模块扩展）**

| topic | type 示例 | 说明 |
|-------|-----------|------|
| `job` | `job.created` / `job.progress` / `job.log` / `job.finished` | 任务状态与日志（payload 含 `job_id`、`host_id`） |
| `host` | `host.metrics` / `host.agent_status` | 1 秒/批量指标采样、Agent/主机在线状态（payload 含 `host_id`） |
| `alerts` | `alert.triggered` / `alert.resolved` / `alert.delivery` | 告警事件与投递结果（payload 含 `host_id` 可空） |
| `resources` | `site.status` / `database.status` / `container.status` / `cert.expiring` | 资源摘要状态变化（含 `host_id`） |
| `plugins` | `plugin.status` / `plugin.notification` | 插件启停、插件 UI 通知（含当前 `host_id` 若相关） |
| `system` | `system.bootstrap_required` / `system.settings_changed` / `stream.overflow` | 初始化状态与系统级通知 |

> 注意：`host` 是 SSE 主题名，`host.metrics` 是事件类型；不要订阅 `host:metrics`。

### 3.2 WebSocket：`GET /api/v1/ws/terminal/{session_id}`

- 终端会话在 `POST /api/v1/terminal/sessions` 创建时绑定 `host_id` 与用户；WS 握手校验会话 Cookie、`Origin` 同源与 session 归属。
- 帧：**二进制帧**为原始 PTY 字节；**文本 JSON** 控制消息 `{type:"resize",cols,rows}`、`ping/pong`、`{type:"exit",code}`、`{type:"error",code,message}`。
- 限制：单帧二进制 ≤ 64 KiB；输出有界缓冲；空闲 30 分钟 / 最长 8 小时（配置）；断线即结束会话（v0.1 不支持 reattach）。
- 远程主机终端经 Server↔Gateway 逻辑流转发，对浏览器透明。

## 4. Server ↔ Agent 协议（v1）

### 4.1 本地传输与认证（v0.1 默认）

- 传输：Unix Domain Socket `/run/rspanel/agent.sock` 上的 HTTP/1.1（`/health/v1`、`/rpc/v1`、`/events/v1`、`/ws/v1/terminal/{stream_id}`、`/files/v1/content`）。
- 目录 `/run/rspanel`：`0750 root:rspanel`（由 packaging tmpfiles 创建；不要依赖 systemd `RuntimeDirectory` 默认 root:root）；socket `0660 root:rspanel`（Agent 创建）。
- 认证：Agent 读取 `SO_PEERCRED`，仅允许 UID 等于 `rspanel` 服务用户（`allowed_uid` 可显式配置）；不监听任何入站 TCP 端口。
- Agent 所有请求带 `X-Request-Id` 与 JSON-RPC `meta` 审计上下文；Agent 仅写结构化日志（journald），不写业务审计库。

### 4.2 远程传输：Agent Gateway（M7+，见 [multi-host.md](multi-host.md) §4）

- **方向**：远程 Agent **不监听入站端口**，主动出站连接 `wss://<gateway>:7443/agent/v1/connect`（TLS 1.3 + mTLS，ALPN `rspanel-agent/1`；Agent 校验服务端证书/主机名，Server 校验客户端证书链、有效期、吊销与 SAN `urn:rspanel:host:<host_id>`）。
- **注册**：一次性 enrollment token（哈希存储、TTL 10 分钟）+ CSR → 控制面创建/关联 host（pending 或自动批准）→ 签发 90 天客户端证书；轮换/吊销流程见 multi-host §3。
- **多路复用帧**（大端）：头 `ver(1)=1 | type(1) | flags(2) | stream_id(4) | length(4)` + payload。类型：`HELLO(0x01)`、`RPC_REQUEST(0x02)`、`RPC_RESPONSE(0x03)`、`EVENT_SUBSCRIBE(0x04)`、`EVENT(0x05)`、`STREAM_OPEN(0x06)`、`STREAM_DATA(0x07)`、`STREAM_CLOSE(0x08)`、`CANCEL(0x09)`、`PING(0x0A)`、`PONG(0x0B)`、`ERROR(0x0C)`、`FLOW_UPDATE(0x0D)`。
- `stream_id`：发起方分配（Server 奇数、Agent 偶数，0 保留连接级控制）；单帧上限 1 MiB，`STREAM_DATA` payload ≤ 64 KiB；连接/流级窗口流控；超限/畸形帧记录并关闭连接。
- 载荷复用 v1 语义：`RPC_*` 为 JSON-RPC 信封 + `meta`；`EVENT_*` 为 SSE 事件信封；`STREAM_*` 承载终端/文件/Job 日志流；取消经 `CANCEL` 映射到 Agent 取消令牌。
- 心跳：10s `PING/PONG`，连续 3 次无响应视为断连；重连指数退避（1s→30s 上限）；旧代连接/操作由 `operation_id`/`fencing_token` 隔离。

### 4.3 健康检查、版本协商与能力

`GET /health/v1` 与 Gateway `HELLO` 返回：

```json
{
  "protocol": "v1",
  "protocol_version": "1.0.0",
  "agent_version": "0.2.0",
  "build": "git-sha/date",
  "host_id": "local",
  "boot_id": "b1f0...",
  "os": { "id": "debian", "version_id": "12" },
  "arch": "aarch64",
  "min_server_version": "0.2.0",
  "max_server_version": "0.3.x",
  "capabilities": {
    "systemd": true,
    "pkg": { "version": 1, "manager": "apt" },
    "web_server": { "version": 1, "kind": "openresty", "installed": true },
    "container": { "version": 1, "engine": "docker", "installed": true },
    "firewall": { "version": 1, "backend": "ufw", "active": true },
    "methods": {
      "files": { "version": 1, "methods": ["files.list", "files.stat"] },
      "sites": { "version": 1, "methods": ["sites.apply", "sites.remove"] }
    }
  }
}
```

- **版本兼容**：协议主版本 `1` 内向后兼容增量；Server 校验 `min_server_version <= server_version <= max_server_version`；协议主版本不匹配返回 `protocol_mismatch` 并拒绝调用；方法不在能力清单时区分 `dependency_missing`（宿主未安装组件）与 `agent_out_of_date`（Agent 版本不支持）。
- **能力目录**：`rspanel-proto` 的 `CapabilityCatalog` 维护方法 → 最低协议/Agent 版本、宿主能力与风险级别；契约测试校验文档方法表、Agent 方法白名单与 Catalog 一致。
- **滚动升级**：允许兼容窗口内版本偏斜；升级 Job 排空 → 安装签名 Agent-only 包 → 重启 → `HELLO`/能力复核 → 失败回滚（见 multi-host §10）。

### 4.4 一元 RPC：`POST /rpc/v1`

请求：

```json
{
  "jsonrpc": "2.0",
  "id": "0190f3c4-7b1e-7d2a-9a3e-2f6b8c1d4e5f",
  "method": "sites.apply",
  "params": { "site_id": "...", "config": {}, "expected_version": 3 },
  "meta": {
    "request_id": "0190f3c4-...",
    "host_id": "local",
    "actor": { "kind": "user", "id": "...", "username": "admin" },
    "job_id": "0190f3c4-...",
    "operation_id": "0190f3c4-...",
    "fencing_token": "7"
  }
}
```

- 约定：`id` 为字符串 UUID；`params` 恒为对象；`result` 恒为对象；`meta.host_id` 必填且在 Agent 侧校验与自身身份一致，不匹配返回 `host_mismatch`；`meta` 不用于授权（鉴权在 server），Agent 只做参数/目标安全校验与操作围栏。
- 方法命名：`<namespace>.<action>`，命名空间：`host.*`、`files.*`、`terminal.*`、`pkg.*`、`sites.*`、`databases.*`、`containers.*`、`security.*`、`operations.*`。未知方法返回 JSON-RPC `-32601`；参数 schema 错误 `-32602` 且 `data.code = "invalid_argument"`。
- 文件能力统一使用 `files.*`（不使用 `fs.*`）；文件流 `/files/v1/content`。

**标准错误码（`error.data.code`）**

| code | JSON-RPC code | 含义 |
|------|---------------|------|
| `invalid_argument` | -32602 | 参数校验失败（`details.field`） |
| `not_found` | -32004 | 目标资源/路径不存在 |
| `already_exists` | -32009 | 目标已存在 |
| `permission_denied` | -32003 | 操作或路径被安全策略拒绝 |
| `path_outside_scope` | -32003 | 路径越界/符号链接逃逸 |
| `operation_conflict` | -32009 | 状态冲突（如进行中的操作） |
| `stale_operation` | -32009 | `fencing_token` 过期/操作已被替代 |
| `host_mismatch` | -32003 | 请求 `host_id` 与 Agent 身份不一致 |
| `config_validation_failed` | -32010 | 配置校验失败（Nginx/sshd 等） |
| `apply_failed_rolled_back` | -32011 | 应用失败并已回滚 |
| `dependency_missing` | -32012 | 缺少依赖（包/服务/引擎） |
| `not_supported` | -32013 | 宿主不支持该能力/后端 |
| `agent_out_of_date` | -32013 | Agent 版本过旧不支持该方法 |
| `timeout` | -32014 | 超时 |
| `cancelled` | -32015 | 被取消 |
| `internal` | -32603 | 内部错误（不暴露细节） |

**方法命名空间（v0.1 概要，精确 schema 见 `rspanel-proto` 与模块文档）**

| 命名空间 | 方法示例 | 模块 |
|----------|----------|------|
| `host` | `host.info`、`host.metrics.snapshot`、`host.metrics.range`、`host.process.list/kill`、`host.service.list/action/logs`、`host.toolbox.info`、`host.timezone.set`、`host.journal.vacuum`、`host.docker.prune`、`host.updates.check` | [host-monitoring](modules/host-monitoring.md) |
| `pkg` | `pkg.info`、`pkg.install`、`pkg.remove`、`pkg.list_installed` | 站点/数据库/安全模块复用 |
| `terminal` | `terminal.open`、`terminal.close`（数据走 WS） | [terminal-files](modules/terminal-files.md) |
| `files` | `files.stat/list/read/write/mkdir/rename/remove/copy/chmod/chown/archive/extract`（内容流 `/files/v1/content`） | [terminal-files](modules/terminal-files.md) |
| `sites` | `sites.list_servers/install_server/server_action/apply/remove/status/logs/cert_upload/cert_issue/cert_list` | [sites-proxy](modules/sites-proxy.md) |
| `databases` | `databases.capabilities/test_connection/test_auth/install/instance_action/list_databases/create_database/drop_database/list_users/create_user/drop_user/grant/change_password` | [databases](modules/databases.md) |
| `containers` | `containers.capabilities/status/install_engine/list/action/logs/stats/exec_open/images.*/networks.*/volumes.*/stacks.*` | [containers-apps](modules/containers-apps.md) |
| `security` | `security.firewall.*`、`security.ssh.*`、`security.fail2ban.*`、`security.baseline.check` | [security-firewall](modules/security-firewall.md) |
| `operations` | `operations.status`、`operations.list`（重连对账/围栏查询） | [privileged-agent](modules/privileged-agent.md) |

### 4.5 事件订阅：`GET /events/v1`（本地）；Gateway `EVENT_SUBSCRIBE/EVENT`（远程）

- 事件 `data` 为 JSON `{ "topic": "...", "type": "...", "ts": i64, "payload": { ... } }`；宿主相关 `payload` 含 `host_id`；`id` 仅用于重连去重提示。
- 事件类型示例：`host.metrics`、`host.agent_status`、`job.progress`、`job.log`、`job.finished`、`service.status`、`site.applied`、`security.ssh.confirm_deadline`。
- Agent 不提供历史事件重放；断连后 server 通过 RPC 补偿查询（Job 对账、指标范围等）。

### 4.6 流接口

- **终端**：本地 `/ws/v1/terminal/{stream_id}`；远程经 Gateway `STREAM_*` 帧承载同一二进制 PTY 字节 + JSON 控制帧（`resize/close/exit/error/ping`）；`stream_id` 由 `terminal.open` 返回并绑定 `host_id`。
- **文件内容**：本地 `/files/v1/content` 流式 `GET`（Range/ETag）与 `PUT`（临时文件 + 原子替换）；远程经 `STREAM_*` 承载分片与流控；路径安全规则同 `files.*`。

## 5. 插件 Host ABI 与 UI 桥（v1）

插件是 WASM Component Model 组件（`plugin.wasm`，wasm32-wasip2/组件模型魔数校验）；WIT 定义位于 `crates/rspanel-plugin/wit/rspanel-plugin.wit`（package `rspanel:plugin@1.0.0`，world `plugin`），由 `wasmtime 52` 宿主加载。插件 UI 与包格式见 [modules/plugin-system.md](modules/plugin-system.md)。

**导出（插件实现）**

- `init(config-json: string) -> result<_, string>`：启用/加载时调用一次；host 传入 JSON `{plugin_id, version, permissions}`。
- `handle(request { method, payload-json, host-id? }) -> result<response { status, payload-json }, string>`：RPC 调用；`host-id` 为可选目标主机（v0.1 仅 `local`）；响应 `status: u16` + `payload-json`，单次 ≤256KiB。
- `on-event(event)`（可选，需事件订阅权限，默认不订阅）——v0.1 MVP 尚未导出，后续扩展。

**导入（宿主实现，按 manifest 权限逐项授权）**

| WIT 接口 | 权限字符串 | 说明 |
|----------|------------|------|
| `rspanel:plugin/kv@1.0.0` (`kv`) | `kv` | `get/set/delete/list-prefix`；键 ≤255B、值 ≤64KiB、总配额 1MiB/10k 键 |
| `rspanel:plugin/log@1.0.0` (`log`) | `log`（默认允许） | `info/warn/error` 结构化日志（去控制字符、截断 2KiB） |
| `rspanel:plugin/http@1.0.0` (`http`) | `http:<https-origin>` 或 `http:*`（高风险显式确认） | `request(http-request) -> http-response`；仅 HTTPS、origin 匹配、SSRF/私网/环回/元数据拒绝+IP 固定、5s、请求≤256KiB/响应≤512KiB、无自动重定向、危险头拒绝（含 `Authorization`） |
| `rspanel:plugin/notify@1.0.0` (`notify`) | `notify` | `send(title, message, host-id?)` → SSE `plugins/plugin.notification`，单次上下文速率上限 20，不能读取通道凭据 |
| `rspanel:plugin/capability@1.0.0` (`capability`) | `capability:<capability-id>@<all|host:ID|group:ID>` | `call(capability-id, method, params-json, host-id?) -> string`；经 server 代理只读 Agent 能力，校验插件范围 + 调用用户权限交集并审计 |

**规范能力 ID（只读低风险白名单，v0.1/M7）**

| 能力 ID | 目标 Agent 方法 | 说明 |
|---------|-----------------|------|
| `host.metrics.read` | `host.metrics.snapshot` / `host.metrics.range` | 读取指定主机指标 |
| `containers.read` | `containers.status` / `containers.list` / `containers.stats` | 读取容器状态/摘要 |
| `sites.read` | `sites.list_servers` / `sites.status` | 读取站点/服务器状态 |
| `databases.read` | `databases.capabilities` / `databases.test_auth` / `databases.list_databases` / `databases.list_users` | 读取数据库能力/认证/库与用户列表 |

> 不向插件开放终端、文件读写、包管理、主机服务变更等高风险能力；后续扩展需新 ADR。统一能力 ID 映射由 `CapabilityCatalog` 维护；禁止使用 `host.metrics:read`、`containers.list.read`、`container.read` 等非规范写法。

**资源限制（已实现）**：WASI 仅提供最小默认拒绝上下文（无 preopen 文件系统、无环境变量/参数、stdio 关闭、socket 地址与 DNS 默认全部拒绝）；wasmtime `consume_fuel` + `epoch_interruption`（默认 5s、manifest 可下调，10ms tick）、StoreLimits 内存/实例/表/内存数上限（默认 64 MiB、manifest 可下调）；trap/超限返回 `plugin_error`/`plugin_resource_limit`，自动卸载并置 `error`（`plugins.disable` 审计 + SSE）；同一插件 Store Mutex 串行化。

**插件 UI 托管与桥（唯一方案）**

- 静态资源唯一路径：`GET /plugin-ui/<plugin_id>/<version>/<path>?ticket=...`，**不依赖会话 Cookie**；访问需短时 `ui_ticket`，由 `POST /api/v1/plugins/{id}/ui-ticket` 在用户已认证、有 `plugins:read`、插件启用时签发（HMAC 绑定 user+plugin+version+host_id+过期，默认 5 分钟）；访问时再校验 ticket、用户 active/权限、插件启用/版本；仅允许 `ui/**`/`assets/**`；严格 CSP、HTML `Cache-Control: no-store`、静态资源 ETag 内容哈希+304。安全入口启用时路径为 `<basePath>/plugin-ui/...`。
- 前端在内容区以 iframe 加载：`sandbox="allow-scripts"`（**不授予** `allow-same-origin`、`allow-top-navigation`、`allow-forms` 默认），iframe 为 opaque origin。
- `postMessage` 桥：消息 `{source:"rspanel-plugin", pluginId, requestId, kind:"rpc"|"event"|"ready", host_id?, method?, payload?}`；父页面校验 `event.source === iframe.contentWindow`（不依赖 opaque origin 的 `event.origin`，其值为 `"null"`）、`pluginId` 匹配、`requestId` 唯一/未重用、消息大小；所有 RPC 仍经 server 按用户权限 ∩ 插件权限（含 `host_id` 范围）校验；不向 iframe 暴露 Cookie/父页面 DOM/本地存储。
- 插件 RPC `POST /api/v1/plugins/{id}/rpc` 请求可含 `host_id`；能力类方法必须显式带目标 `host_id`（纯控制面方法可省略）；server 校验插件授权范围与用户主机权限交集。

## 6. 版本与兼容规则

- **浏览器 API**：`/api/v1` 内只做向后兼容增量；破坏性变更新增路径版本并保留弃用期；OpenAPI 文档随实现导出。
- **Agent/Gateway 协议**：`v1` 内新增可选字段/方法兼容；破坏性变更提升主版本并在 `/health/v1` 报告；Server 支持跨一个 minor 的 Agent 兼容窗口；Agent-only 包与滚动升级见 multi-host §10。
- **插件 ABI**：`@1.0.0` 语义化版本；插件声明最低宿主 ABI；新增导入接口为 minor，改变签名/语义为 major。
- **SSE/WS 事件**：新增 `type`/payload 字段兼容；不改已有字段类型/含义；前端忽略未知事件；宿主相关事件必须带 `host_id`。
