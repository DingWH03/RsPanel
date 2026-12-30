# 核心契约模块（rspanel-core / rspanel-proto）

## 1. 职责与边界

- **rspanel-core**：纯领域模型与策略，无 I/O、无 tokio/axum/sqlx 依赖。包含：ID/时间工具（UUID v7、UTC ms、`HostId`）、领域枚举（Job 状态、角色、权限常量、错误码分类、主机状态）、配置结构（`server.toml`/`agent.toml` 强类型映射）、共享值对象（分页、排序、SecretRef、HostScope 等）。
- **rspanel-proto**：线协议模型。包含：浏览器 API DTO（serde + utoipa `ToSchema`，全部宿主作用域 DTO 含 `host_id`）、Agent JSON-RPC 请求/响应/事件模型、Gateway 帧模型、SSE 事件信封、插件 manifest/权限/能力目录与 host ABI 请求响应、错误结构（Problem Details / JSON-RPC Error / Problem `host_id`）。不包含业务逻辑与数据库访问。
- **不负责**：持久化（`rspanel-storage`）、HTTP 路由与中间件（`rspanel-server`）、特权系统调用（Agent 领域 crate）、前端组件。

## 2. 关键设计

### 2.1 ID 与时间

- 所有实体 ID 使用 UUID v7 字符串（`Id::now_v7()` 辅助）；API 与存储格式一致，小写带连字符。
- 持久化与内部时间为 UTC epoch 毫秒 `i64`；`rspanel-proto` 提供 `TimestampMs` 序列化为 RFC 3339（毫秒）并在反序列化校验范围。
- 请求 ID 同样为 UUID v7，由中间件生成/接受合法 `X-Request-Id`。
- **HostId**：本地主机保留 `HostId::Local`（序列化 `"local"`）；远程主机为 UUID v7 字符串。所有宿主作用域 DTO/事件/Job/审计必须包含或校验 `host_id`；Agent `meta.host_id` 必须与自身身份一致（本地 `local`/远程证书 SAN）。

### 2.2 权限常量

`rspanel-core::permissions` 定义常量与解析/校验，禁止在业务代码中硬编码字符串：

```text
hosts:read, hosts:manage             # 主机登记/审批/退役/升级（多机；v0.1 仅 hosts:read 查看 local）
host:read, host:manage                # 单主机监控/服务/进程
terminal:use
files:read, files:write
sites:read, sites:manage
databases:read, databases:manage
containers:read, containers:manage
apps:read, apps:manage
security:read, security:manage
users:read, users:manage
audit:read
alerts:read, alerts:manage
plugins:read, plugins:manage
settings:read, settings:manage
secrets:reveal
scheduler:read, scheduler:manage        # v0.2 预留
backups:read, backups:manage            # v0.2 预留
*                                        # 仅 super_admin 内置角色使用
```

- 权限集合匹配：`*` 匹配全部；`resource:*` 可选简写解析为 read+manage（文档统一列完整字符串）。
- 角色、权限字符串与中文/英文展示名由前端映射（稳定 key）。

### 2.3 领域枚举与错误

- Job 状态：`queued / running / reconciling / cancelling / succeeded / failed / cancelled`；Job kind 常量集中定义（如 `sites.apply`、`apps.install`、`databases.install`、`pkg.install`、`hosts.agent_upgrade`）；Job 字段含 `host_id/operation_id/fencing_token`。
- 浏览器 API 错误：`ProblemDetails { type_uri, title, status, detail, code, host_id?, request_id, errors[] }`；`ApiError` 内部枚举映射到稳定 `code` 与 HTTP 状态（实现集中映射，禁止散落 `StatusCode::INTERNAL_SERVER_ERROR` 硬编码），完整错误码见 [api/README.md](../api/README.md) §3.1。
- Agent RPC 错误：`RpcError { code, message, data: { code, details? } }`；错误码表见 [protocols.md](../protocols.md) §4.3（含 `host_mismatch`、`stale_operation`、`agent_out_of_date`）。
- **能力目录**：`rspanel-proto::CapabilityCatalog` 维护 Agent 方法 → 最低协议/Agent 版本/宿主能力/风险级，及插件规范能力 ID（`host.metrics.read`、`containers.read`、`sites.read`、`databases.read`）到 Agent 方法的映射；契约测试校验方法白名单、文档与目录一致。
- 错误消息不含内部路径/SQL/密钥；`details` 仅放结构化、可展示的安全字段（字段名、行号、限制值等）。

### 2.4 配置结构

完整模板以仓库内 [config/server.toml.example](../../config/server.toml.example) 与 [config/agent.toml.example](../../config/agent.toml.example) 为准（下方为关键字段摘要，二者必须同步）。

**`server.toml`（摘要）**

```toml
[server]
bind = "127.0.0.1:7080"
public_url = "https://panel.example.com"   # 可选，用于生成链接
trusted_proxies = ["127.0.0.1/32"]         # 可信反代，启用后信任 X-Forwarded-*（仅取最后一跳）

[database]
url = "sqlite:///var/lib/rspanel/server/rspanel.db"  # 或 postgres://... / mysql://...
max_connections = 8
run_migrations = true

[agent]
socket = "/run/rspanel/agent.sock"
request_timeout_ms = 10000

[agent_gateway]                # 多机扩展（M7+，默认关闭；见 docs/multi-host.md）
enabled = false
listen = "0.0.0.0:7443"
public_url = "wss://panel.example.com:7443/agent/v1/connect"
tls_cert_file = "/etc/rspanel/gateway/tls.crt"
tls_key_file = "/etc/rspanel/gateway/tls.key"
ca_cert_file = "/etc/rspanel/gateway/ca.crt"
ca_key_file = "/etc/rspanel/gateway/ca.key"
enrollment_token_ttl_minutes = 10
heartbeat_interval_secs = 10

[secrets]
master_key_file = "/var/lib/rspanel/server/master.key"

[security]
session_idle_minutes = 120
session_absolute_hours = 24
setup_token_ttl_hours = 24
cookie_secure = "auto"        # auto（按 public_url / trusted proxy）/ always / never
# allow_unsigned_plugins 默认行为：未配置 trusted_signing_keys 时允许但标记 unsigned 并要求确认；配置后强制验签

[retention]
audit_days = 180
job_days = 30
job_log_days = 14
metric_1m_days = 7
metric_5m_days = 30

[plugin]
enabled = true
max_memory_mb = 64
max_execution_ms = 5000
# trusted_signing_keys = ["/etc/rspanel/plugin-trust/example.ed25519.pub"]

[telemetry]
log_level = "info"
```

**`agent.toml`（摘要）**

```toml
[socket]
path = "/run/rspanel/agent.sock"
allowed_uid = 0            # 0 表示自动解析 rspanel 系统用户 UID；也可显式写 UID 或用户名
mode = "0660"

[host]
host_id = "local"              # 本地保留 local；远程由注册流程写入 UUIDv7
metric_sample_interval_ms = 1000
ring_buffer_seconds = 60
heartbeat_interval_secs = 10

[remote]                       # 多机扩展（M7+）：Agent 仅主动出站 mTLS，不监听入站端口
enabled = false
gateway_url = "wss://panel.example.com:7443/agent/v1/connect"
cert_file = "/etc/rspanel/agent/host.crt"
key_file = "/etc/rspanel/agent/host.key"
ca_file = "/etc/rspanel/agent/ca.crt"

[terminal]
default_shell = ""          # 空则取 root 用户默认 shell
idle_timeout_minutes = 30
max_session_hours = 8
max_sessions_per_user = 5

[files]
managed_root_mode = "host"  # host: 允许经权限校验的宿主路径；chroot 模式留待后续
max_edit_bytes = 2097152
max_upload_bytes = 2147483648

[sites]
managed_include_dir = ""    # 空则按探测到的 Web 服务器配置决定
cert_dir = "/etc/rspanel/certs"
acme_root = "/var/www/rspanel-acme"        # HTTP-01 challenge web root (0755)
acme_account_key = "/var/lib/rspanel/agent/acme/account.key" # 0600 root
acme_allow_local = false                   # tests only: allow loopback http:// ACME directory

[stacks]
root = "/opt/rspanel/stacks"  # 受管 Compose stack 根目录（Agent 解析；控制面不存绝对路径）

[security]
ssh_confirm_window_secs = 60

[log]
level = "info"
```

- 配置加载：自定义 serde 加载；未知字段默认拒绝（`deny_unknown_fields`），避免拼写错误导致不安全默认；路径类配置必须为绝对路径（测试/开发可用显式 `--config` 临时文件）。
- 配置权限：`/etc/rspanel/server.toml` root:rspanel 0640（含数据库密码时 0600 或使用 0600 EnvironmentFile）；`/etc/rspanel/agent.toml` root:root 0600；`/run/rspanel` 由 packaging tmpfiles 创建为 0750 root:rspanel。
- 环境变量覆盖前缀：`RSPANEL_SERVER__...` / `RSPANEL_AGENT__...`（双下划线表示嵌套）；仅用于部署便利，文档示例注明敏感值优先通过文件权限保护而非明文 env。

### 2.5 分页与查询类型

`PageQuery { limit: Option<u32>, cursor: Option<String> }`（默认 20，上限 100）；`Page<T> { items: Vec<T>, next_cursor: Option<String> }`；`Cursor` 编解码集中在 `rspanel-proto`/`rspanel-server`，客户端不解析。

## 3. 接口与产出

- 导出 OpenAPI：`rspanel-proto` 的 DTO 均标注 `utoipa::ToSchema`；`rspanel-ctl export-openapi` 汇总生成 `docs/api/openapi.json`。
- 契约测试：序列化/反序列化 golden 样例（时间格式、Problem Details、JSON-RPC 信封、事件信封、插件 manifest）。
- 后端配置解析单元测试：合法示例、未知字段拒绝、非法路径、环境变量覆盖。

## 4. 权限与审计

- 本模块不直接处理请求；权限常量被 server/agent 共同引用。新增权限必须同步 [users-rbac.md](users-rbac.md)、[security-model.md](../security-model.md) 与测试。
- 新增错误码必须同步 [api/README.md](../api/README.md) 或 [protocols.md](../protocols.md)。

## 5. 验收要点

- `cargo test -p rspanel-core -p rspanel-proto` 覆盖 ID/时间/权限匹配/配置解析/DTO golden 样例。
- 任何 crate 若需要新的跨模块类型，先放入 `rspanel-proto` 再使用；不存在重复定义。
- 配置示例与文档一致；未知字段拒绝测试通过。

## 6. 后续

- 插件 WIT 生成绑定（`wasmtime::component::bindgen!`）类型与 `rspanel-proto` 的关系在 M6 细化。
- 配置 schema 迁移/兼容策略（版本字段）随首个发布版本补充。
