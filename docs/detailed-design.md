# RsPanel 详细设计

本文描述 RsPanel 关键流程、状态机、并发控制、错误处理与降级策略。系统结构与模块边界见 [architecture.md](architecture.md)；多机扩展（远程 Agent、Gateway、主机上下文、操作围栏）见 [multi-host.md](multi-host.md)；各模块的接口/数据/验收细节见 [modules/README.md](modules/README.md)；线协议见 [protocols.md](protocols.md)。

> 约定：除特别说明外，涉及时间的持久化字段均为 UTC epoch 毫秒（`i64`），API 输出为 RFC 3339 字符串；资源 ID 为 UUID v7（小写带连字符字符串）。

## 1. 启动与首次初始化

### 1.1 进程启动

1. systemd 启动 `rspanel-agent.service`（`root`）：读取 `/etc/rspanel/agent.toml` → 探测系统能力（包管理器、systemd、防火墙后端、Web 服务器、容器引擎等）→ 校验受管目录权限 → **启动恢复**：扫描 `/var/lib/rspanel/agent/pending/` 未完成确认事务（过期立即回滚/未过期恢复定时器）与 `/var/lib/rspanel/agent/operations/` 未完成操作日志（用于重连对账）→ 本地模式绑定 UDS `/run/rspanel/agent.sock`（目录 `/run/rspanel` 由 tmpfiles 创建为 0750 `root:rspanel`；socket 0660）→ 若 `[remote].enabled=true`（M7+）主动出站 mTLS 连接 Gateway（不监听入站端口）→ 注册能力清单 → 进入服务循环。
2. systemd 启动 `rspanel-server.service`（`rspanel`）：读取 `/etc/rspanel/server.toml` 与主密钥文件 → 初始化日志/指标 → 连接元数据库并执行迁移（`migrate` 权限内建，失败则退出并记录）→ 加载插件清单（未启用/校验失败的不加载）→ 启动 Job 调度器与告警评估器 → 初始化 `AgentRegistry`（本地 UDS；若启用多机则启动 Gateway 监听并加载 CA/证书）→ 尝试连接本地 Agent（失败不阻塞启动，标记该主机 `agent_unavailable`）→ 监听 `127.0.0.1:7080`（默认）。
3. `/readyz`：**仅表示控制面就绪**（配置有效、数据库可访问且迁移完成、事件总线/调度器/插件管理器运行、若启用 Gateway 则其监听与 CA 正常）。**不要求任何 Agent/主机在线**；返回 `200` 或 `503` 并附控制面组件状态（不含敏感细节）。主机健康通过 `/api/v1/hosts` 摘要与 `/api/v1/hosts/{host_id}/health` 查询；`/healthz` 只表示进程可响应。

### 1.2 首次初始化（setup token）

```mermaid
sequenceDiagram
    autonumber
    participant Admin as 管理员（主机终端）
    participant Ctl as rspanel-ctl
    participant FS as /var/lib/rspanel
    participant S as rspanel-server
    participant B as 浏览器
    Admin->>Ctl: sudo rspanel-ctl setup-token
    Ctl->>FS: 读取是否已有用户
    alt 尚无用户
        Ctl->>FS: 写入 setup-token.json（token 哈希 + 过期时间，0600 rspanel）
        Ctl-->>Admin: 输出一次性 token（仅此一次明文）
    else 已初始化
        Ctl-->>Admin: 拒绝并提示使用 reset-admin 等命令
    end
    B->>S: POST /api/v1/auth/setup {token, username, password}
    S->>S: 校验：系统无用户候选中、token 未过期且哈希匹配
    S->>S: 校验密码强度；Argon2id 生成哈希
    S->>S: 事务：创建 SuperAdmin + 标记 token 已用 + 写审计
    S-->>B: 200 + Set-Cookie（会话）+ CSRF
```

- setup token 文件由 `rspanel-ctl` 以原子写入（临时文件 + rename，0600，owner `rspanel`）；token 为 32 字节随机数 Base64URL（至少 256 bit 熵）；有效期 24 小时。
- 初始化成功后立即删除 token 文件并将标记写入元数据库；之后 `/api/v1/auth/setup` 始终返回 `409 already_initialized`（即使提交有效旧 token）。
- 本地应急恢复：`sudo rspanel-ctl reset-admin --username <name>` 生成一次性重置 token（仅本机 root 可执行，写审计）。

## 2. 认证、会话与 API Token

### 2.1 登录与会话

```mermaid
sequenceDiagram
    autonumber
    participant B as 浏览器
    participant S as rspanel-server
    participant DB as 元数据库
    B->>S: POST /api/v1/auth/login {username, password, [totp]}
    S->>DB: 查询用户 + 限速计数（用户名/IP）
    S->>S: Argon2id 校验（恒定时间比较；用户不存在也执行伪校验）
    alt 启用 TOTP
        S->>S: 校验 6 位码/恢复码（±1 时间窗，防重放）
    end
    S->>DB: 创建 session（仅存 token 哈希）+ 更新 last_login_at + 审计
    S-->>B: 200 + Set-Cookie: rspanel_session（HttpOnly, SameSite=Strict, Secure 按配置）+ CSRF 信息
```

- **Cookie**：名称 `rspanel_session`；`HttpOnly`、`SameSite=Strict`、`Path=/`、按配置 `Secure`（TLS 反代场景要求 `trusted_proxy` 配置后才信任 `X-Forwarded-Proto`）；不设 `Domain`。
- **会话**：默认空闲超时 2 小时、绝对超时 24 小时；服务端保存 token 的 SHA-256 哈希；每次请求验证会话未撤销、未过期；滑动更新 `last_seen_at`（节流写库，如 ≤1 次/分钟）。
- **CSRF**：登录后下发 CSRF token（与会话绑定，可用于 `GET /api/v1/auth/csrf` 获取）；除 `GET/HEAD/OPTIONS` 外的 Cookie 认证请求必须携带 `X-Rspanel-CSRF`，校验失败返回 `403 csrf_invalid`。API Token 请求不要求 CSRF（无 Cookie 环境），但仍做 Origin 检查（若存在）。
- **限速**：按 `username+IP` 与 `IP` 双层滑动窗口；默认 5 次失败/5 分钟触发退避（指数延迟/临时锁定，配置可调）；成功登录清零对应计数。
- **登出**：删除/撤销会话，清除 Cookie；修改密码、禁用用户、角色/权限重大变更时撤销该用户全部或相关会话。
- **TOTP**：RFC 6238，默认 SHA-1/6 位/30 秒；secret 用主密钥加密存储；启用时生成一次性恢复码（哈希存储）；校验记录最近使用时间步防重放。
- **CORS**：默认不启用跨域；仅当显式配置允许来源时启用严格白名单，且禁用通配符 Credentials。

### 2.2 API Token

- 令牌格式：`rsp_<token_id>_<secret>`（前缀用于识别与审计，secret 仅创建时返回一次）；数据库保存 secret 的哈希与 token 元数据（名称、创建人、`scopes`、`host_scope_json`、过期时间、最后使用时间、撤销时间）。`scopes` 省略时默认为创建者权限中的只读集合（`*:read` 类权限），不授予写/终端/凭据揭示；`host_scope` 默认 `all`（仍受创建者主机范围限制）。
- 校验：Bearer 认证 → 哈希比对（恒定时间）→ 检查过期/撤销/用户状态 → 有效权限 = `用户角色权限 ∩ token.scopes ∩ 主机范围`（v0.1 均为全局/local）；敏感操作（查看凭据、终端、用户管理）需要显式 scope，不会被默认授予。
- 审计记录 token id 前缀，不记录明文 token。

## 3. 请求处理链与权限校验

中间件顺序（从外到内）：

1. `SetRequestId`：读取/生成 `X-Request-Id`（UUID v7），写入 response header 与 tracing span。
2. `AccessLog`：记录 method/path/status/latency/request_id；不记录 body 与 Cookie/Authorization。
3. `SecurityHeaders`：`X-Content-Type-Options: nosniff`、`X-Frame-Options: DENY`、`Referrer-Policy: no-referrer`、CSP（前端页面与插件 iframe 分开策略）、`Cache-Control: no-store`（API）。
4. `RateLimit`：对登录、终端创建、文件上传、Agent 代理调用等设置独立限额。
5. `Auth`：Cookie 会话 或 Bearer API Token；解析出 `AuthContext { user_id, username, roles, permissions, host_scope, session_id?, token_id?, csrf_token? }`。
6. `Csrf`：Cookie 认证的非安全方法校验 `X-Rspanel-CSRF`；同时校验 `Origin`/`Referer` 与 `Host` 一致（同源）。
7. `RequirePermission("<perm>")`：路由级权限检查；Service 内做资源级/状态级检查（例如目标站点存在、版本兼容、危险操作确认字段）。
8. `HostContext`：解析并校验 `host_id`（路径参数/请求体/query；主机级 API 为 `/hosts/{host_id}/...`；控制面资源创建必填 `host_id`，v0.1 唯一有效值 `local`）；校验用户/Token 的主机范围；不存在返回 `404`、无权返回 `403`、禁用/退役返回 `409`、离线由后续 Agent 调用返回 `503 host_offline`。
9. Handler → Service。

**错误模型**：所有 API 错误使用 RFC 9457 Problem Details（`application/problem+json`）：

```json
{
  "type": "https://rspanel.dev/problems/agent-unavailable",
  "title": "Agent is unavailable",
  "status": 503,
  "detail": "Host agent is not reachable",
  "code": "host_offline",
  "host_id": "local",
  "request_id": "0190f3c4-...",
  "errors": [{ "field": "port", "code": "out_of_range", "message": "must be 1..=65535" }]
}
```

- 字段校验用 `errors[]`；`detail` 面向调用者但不得泄露内部路径、密钥或 SQL；内部错误映射表集中在 `rspanel-server::api::error`。
- 权限不足统一 `403 forbidden`（不区分“资源不存在但无权访问”时可返回 `404` 防枚举）；未认证 `401 unauthorized`；限流 `429` + `Retry-After`。
- 幂等：创建类 POST 支持可选 `Idempotency-Key` 头；同一用户 + 路由 + key 在 24 小时内返回首次结果/Job（存储于元数据库 `idempotency_keys` 表，短保留）。

## 4. Agent RPC 调用设计

### 4.1 调用链

`rspanel-agent-client` 提供 `AgentRegistry` 与 `AgentTransport` 抽象：`UnixSocketTransport`（本地 UDS 连接池，hyper over UnixStream）与 `GatewayTransport`（M7+，经 Agent Gateway 多路复用帧，映射同一 RPC/事件/流语义）。业务层只按 `host_id` 取 transport：

- 一元调用：本地 `POST /rpc/v1`，远程 `RPC_REQUEST/RPC_RESPONSE` 帧，载荷均为 JSON-RPC 2.0 信封 `{ "jsonrpc":"2.0", "id":"<uuid>", "method":"files.list", "params": {...}, "meta": {"request_id":"...","host_id":"local","actor":{...},"job_id":"...","operation_id":"...","fencing_token":"..."} }`。`host_id` 在 `meta` 必填；Agent 校验其与自身身份一致（本地为配置的 host_id/`local`，远程校验证书 SAN `urn:rspanel:host:<host_id>`），不一致返回 `host_mismatch`。
- 超时：按方法类别配置（查询 5s、文件元数据 10s、系统安装类默认 30s 或由 Job 执行走流式不设短超时）；只对幂等只读方法在断连后自动重试一次；变更操作超时/断连由 Job 进入 `reconciling` 对账（§5），禁止盲目重试。
- 错误映射：Agent 返回稳定错误码（`permission_denied`、`not_found`、`invalid_argument`、`path_outside_scope`、`config_validation_failed`、`apply_failed_rolled_back`、`dependency_missing`、`operation_conflict`、`stale_operation`、`host_mismatch`、`agent_out_of_date`、`not_supported`、`timeout`、`cancelled`、`internal`），server 映射为对应 HTTP 状态与 Problem `code`（如 `host_offline` 503、`dependency_missing` 409、`agent_out_of_date` 409、`config_validation_failed` 422）；未知错误记录日志并包装为 `agent_error`。
- 审计上下文：server 在 `meta` 传递 `request_id`/`host_id`/`actor`/`job_id`（及 `operation_id`/`fencing_token`）；Agent 记录结构化日志（不自行写业务审计表）；敏感参数（密码、token、私钥）标记 `redacted`；操作日志持久化最小状态（§5.2、multi-host §7）。

### 4.2 能力发现与版本协商

- `GET /health/v1`（本地）与 Gateway `HELLO`（远程）返回：`protocol:"v1"`、`protocol_version`（semver）、`agent_version`、`build`、`host_id`、`boot_id`、`os`、`arch`、`min_server_version`、`max_server_version`、`capabilities`（宿主能力 + 方法级 `methods` 清单/版本）。完整结构见 [protocols.md](protocols.md) §4.3。
- `AgentRegistry` 按 `host_id` 缓存能力清单并在启动/重连/升级后刷新；`CapabilityCatalog`（`rspanel-proto`）定义方法 → 最低协议/Agent 版本/宿主能力；前端按能力禁用/引导入口，而不是运行时报错。
- 协议主版本不匹配返回 `protocol_mismatch` 并拒绝调用；方法缺失区分 `dependency_missing`（宿主未安装组件）与 `agent_out_of_date`（Agent 版本过旧）；Server 支持跨一个 minor 的 Agent 兼容窗口；滚动升级与 Agent-only 包见 [multi-host.md](multi-host.md) §10。

## 5. 长任务（Job）设计

### 5.1 状态机

```mermaid
stateDiagram-v2
    [*] --> queued
    queued --> running: 调度器领取
    queued --> cancelled: 用户取消/超时
    running --> succeeded: 全部步骤完成
    running --> failed: 明确失败（校验/执行错误）
    running --> reconciling: 超时/断连/Server 重启无法确认
    reconciling --> succeeded: Agent 操作日志确认成功
    reconciling --> failed: 确认失败/未执行/对账超时
    running --> cancelling: 请求取消
    cancelling --> cancelled: 确认停止
    cancelling --> failed: 取消失败
    failed --> queued: 人工重试（生成新 attempt/operation）
    succeeded --> [*]
    cancelled --> [*]
    failed --> [*]
```

- 字段：`id`（UUIDv7）、`host_id`（必填）、`kind`（如 `sites.apply`、`apps.install`、`databases.install`、`pkg.install`、`hosts.agent_upgrade`）、`target_type/target_id`、`params_json`（脱敏；敏感参数仅存 secret 引用）、`status`、`attempt`、`operation_id`、`fencing_token`、`progress`（0–100 或 `null`）、`message`、`created_by`、`created_at`、`started_at`、`finished_at`、`lease_expires_at`、`cancel_requested_at`、`error_json`、`idempotency_key`（按 `(host_id,user,scope,key)` 幂等）。
- **并发限制**：按主机维度 + 全局维度分层：同主机同目标串行（`host_id + target_type + target_id`）；同主机按 kind 限额（如包安装/数据库安装 1、容器拉取 2、站点 apply 按站点串行）；全局独占操作（如某类全局包锁）仍全局 1。目标主机存在未完成冲突 Job 时，新请求返回 `409 operation_conflict` 或按模块约定返回现有 Job；主机离线时其队列暂停（可配置快速失败），不影响其他主机。
- **围栏与操作日志**：每次执行生成新的 `operation_id` 与高熵/单调 `fencing_token`；Agent 在 `/var/lib/rspanel/agent/operations/<operation_id>.json`（root 0600，有限保留）持久化 `operation_id/job_id/host_id/method/params_hash/state(started|succeeded|failed)/started_at/deadline/result_summary`。Agent 对重复 `operation_id`（同方法/参数哈希/同 token）重放首次成功/失败结果，不同参数返回 `operation_conflict`，对旧 `fencing_token` 返回 `stale_operation`，对更新的 token 允许接管未完成操作；记录以 0600 临时文件原子 rename 写入，`operation_id` 仅允许安全字符且拒绝路径穿越；操作完成写入最终状态。该日志仅是最小恢复状态，不是业务数据。
- **取消**：取消写入取消标志并通知 Agent（本地 RPC 取消/远程 `CANCEL` 帧映射到取消令牌）；不可中断步骤等待完成或标记 `cancelling`；最终以 Agent 确认/超时为准；取消也写审计。
- **崩溃/断连恢复**：Server 启动时将 `running/cancelling` 且租约过期（`lease_expires_at`）的 Job 转入 `reconciling`（**不直接判失败**，避免与仍在执行的 Agent 分裂）；重连 Agent 后经 `operations.status(operation_id)` / `operations.list` 对账：确认成功→`succeeded`，确认失败→`failed`，不存在→按是否幂等决定重试（仅幂等操作可自动重试）或标记 `failed(not_executed)`；超过对账截止仍无结果→`failed(reconcile_timeout)` 并保留人工重新对账入口。未开始的 `queued` 可按策略重新入队（仅幂等/编排可重入 kind）。非幂等操作禁止自动重放。
- **进度与日志**：Agent 通过流式事件发送 `progress` 与 `log` 行；server 按批次写库（如每 200ms 或 64KB flush）并广播 SSE（带 `host_id`/`job_id`）；单 Job 日志上限（默认 2 MiB / 5000 行，可配置，超出截断并标注），保留 14 天后清理。
- **事务与副作用**：创建 Job 与审计同事务；Job 执行器在事务外调用 Agent；终态更新与完成审计同事务。失败时保存结构化 `error_json`，前端可展示摘要与日志尾部。

### 5.2 调度与执行

- 进程内调度器（tokio）从数据库按主机拉取 `queued`（单 server 实例；SQLite 单写者；多实例需 DB 锁/分布式机制，当前不支持多 server 并写，启动时以文件锁/数据库锁阻止多实例）。
- 每个 Job 一个异步任务执行 `kind` 对应编排函数（server 应用服务/Job 处理器），调用 Agent RPC/Gateway；步骤函数记录 step 名称、日志与结果；步骤信息通过 `stream=system` 结构化日志或 SSE payload 的 `step` 字段对外暴露，不单设 `job_steps` 表。
- 执行前：生成 `operation_id`/`fencing_token` 并条件更新 Job 为 `running`（`WHERE status='queued'`）；Agent 开始操作时写操作日志；任何步骤返回明确错误→按模块补偿（配置类由 Agent 原子回滚）→`failed`；断连/超时→`reconciling`，由重连任务对账。

## 6. 配置变更安全模式（Apply / Validate / Rollback）

适用于 Nginx/OpenResty 站点、sshd 配置、防火墙重载等宿主配置变更。统一模式：

```mermaid
sequenceDiagram
    autonumber
    participant S as server（Job）
    participant A as agent（模块）
    participant HS as 宿主系统
    S->>A: apply(desired_state, expected_version)
    A->>A: 校验参数 schema / 危险路径 / 冲突
    A->>A: 渲染配置到临时/受管文件（先写 staging）
    A->>HS: 语法/语义校验（如 nginx -t / sshd -t / firewall --check）
    alt 校验失败
        A-->>S: config_validation_failed（未改动现行配置）
    else 校验通过
        A->>A: 备份当前受管文件 + 记录回滚点（版本哈希）
        A->>HS: 原子替换/重载（reload 或 restart）
        A->>HS: 健康检查（端口/进程/自身探测，带超时）
        alt 健康检查失败
            A->>A: 自动回滚到备份并重载
            A-->>S: apply_failed_rolled_back + 错误详情
        else 成功
            A-->>S: applied(version, observed)
        end
    end
```

- **Nginx/OpenResty**：受管站点配置写入专用目录（如 `/etc/nginx/conf.d/rspanel/<site_id>.conf` 或 OpenResty 对应目录，由 capability 探测确定前缀）；不直接编辑用户手写主配置（仅校验包含 `include`）。apply 前 `nginx -t`，reload 后探测 master 进程与站点端口/HTTP 自检；失败恢复备份并 reload。保留最近 N 个版本备份用于手动回滚。
- **sshd**：修改端口/认证选项时写入 `/etc/ssh/sshd_config.d/`（或受控 include 片段前先检测支持情况）；`sshd -t` 校验；应用后启动确认窗口（默认 60 秒）要求管理员确认“连接正常”，否则自动恢复旧配置并 reload；Web 界面明确提示新端口与防火墙放行要求，避免未放行新端口就关闭旧端口。**待确认事务必须原子持久化**到 `/var/lib/rspanel/agent/pending/<operation_id>.json`（root 0600：旧配置备份、新配置哈希、截止时间、确认 token 哈希、host_id/operation_id）；Agent 启动时扫描：已过期→立即回滚并记录，未过期→恢复定时器；确认接口须校验一次性 token + 当前配置哈希。控制面/Server 崩溃或重启不影响 Agent 本地自动回滚。
- **防火墙**：修改前保存规则快照；批量规则变更以一次事务性 apply 执行；启用/重载失败自动恢复；对可能断开当前管理连接的操作提示风险并要求确认。
- **期望状态与观察状态**：模块保存 `desired_hash` 与最近 `observed_hash`/`observed_at`；server 元数据记录配置版本，Agent 返回实际状态；不一致时 UI 显示“配置漂移”，允许一键重新应用（重新走校验与回滚）。

## 7. 终端会话设计

```mermaid
sequenceDiagram
    autonumber
    participant B as 浏览器（xterm.js）
    participant S as RsPanel-server
    participant A as 目标主机 Agent（host_id）
    participant P as PTY / Shell
    B->>S: POST /api/v1/terminal/sessions {host_id, shell?, cols, rows, cwd?}
    S->>S: 鉴权 terminal:use + 主机范围 + 限流 + 创建 session（绑定 host_id/user）+ 审计
    S->>A: terminal.open {host_id, cols, rows, shell, env_policy}
    A->>P: forkpty(shell, 受控 env, 默认 cwd)
    A-->>S: {stream_id}
    S-->>B: {id, host_id, ws_url}
    B->>S: WebSocket /api/v1/ws/terminal/{id}（Cookie + Origin 校验）
    S->>A: 本地 UDS WS 或 Gateway STREAM_* 帧（绑定同一 host_id）
    B->>S: 二进制帧（stdin）、文本帧 {type:"resize",cols,rows}
    S->>A: 转发（不解释 stdin 内容）
    P-->>A: stdout/stderr → 输出缓冲 + 流
    A-->>S: 二进制帧（stdout/stderr）
    S-->>B: 二进制帧
    B->>S: 关闭 / 超时
    S->>A: terminal.close；A 终止进程组并回收 PTY
```

- **权限与主机绑定**：需要 `terminal:use` 且对目标 `host_id` 有权限；会话在创建时绑定 `host_id` 与用户，后续 WS/流不可切换主机；每次创建/关闭写审计（记录用户、`host_id`、会话 ID、来源 IP、shell、尺寸、持续时长，不记录按键内容）。默认空闲 30 分钟、最长 8 小时（可配置）。
- **隔离与限制**：每会话独立 PTY；输出环形缓冲上限（256 KiB/会话）；单用户并发上限默认 5；写回压超过阈值时暂停读取 PTY；远程会话经 Gateway 流控与帧大小限制。
- **认证**：WS 握手校验会话 Cookie、`Origin` 同源与终端 session 所属用户；不接受 URL query 中的长期 token。
- **终端尺寸/编码**：xterm.js 负责显示与键盘编码；Agent 只透传字节与 `TIOCSWINSZ`；UTF-8 编码按环境配置。
- **审计与合规**：默认不开启按键录制；如后续增加会话录制，需显式开启、加密存储并受独立权限控制并新增 ADR。

## 8. 文件操作与传输

- **路径安全**：所有路径参数相对于允许的根（默认 `/`，但必须是绝对路径规范化后的目标）；拒绝 `..` 逃逸、空字节与非法控制字符；解析并拒绝经由符号链接跳出允许范围的路径（使用 `openat2`/`cap-std` 能力模型逐级打开；对不支持的系统调用组合使用 `O_NOFOLLOW` 逐段验证）；删除/重命名等操作不跟随最终符号链接目标。
- **列表**：分页/上限（如单目录最多返回 2000 项 + 截断标志）；返回类型、大小、权限、mtime、owner/group（可选 uid/gid 解析）。不跟随损坏链接导致失败。
- **读取/编辑**：`files.read` 带字节范围与上限；文本编辑仅允许 ≤ 2 MiB 的 UTF-8/可检测文本（超过则只支持下载或流式查看）；写入先写临时文件（同目录，0600）→ fsync → 原子 rename，保留原权限/属主；可选乐观锁（mtime + size + sha256，冲突返回 `409 file_changed`）。
- **上传/下载**：HTTP 流式转发（分块，不整文件入内存）；上传大小上限可配（默认 2 GiB，分块/断点续传不要求 v0.1）；临时文件位于受管临时目录（0700），失败或取消清理；下载支持 Range（用于媒体/大文件）与 ETag；Content-Disposition 文件名做头注入清洗。
- **归档**：压缩/解压限制条目数、总大小与压缩比（防 zip bomb）；解压前校验所有路径落在目标目录内，拒绝绝对路径与 `..`；保留权限但拒绝 setuid/setgid 位（或按配置清理）。
- **审计**：写操作、下载敏感路径、修改权限、删除等写审计；审计详情记录目标路径与结果，不记录文件内容。

## 9. 监控采样与历史数据

- **Agent 采集**：1 秒高频采样 CPU/内存/交换/网络/磁盘/负载/进程数/磁盘 I/O，维护内存环形缓冲（默认 60 秒 1s 粒度 + 5 分钟 1m 粒度）；读取 `/proc`、`/sys`、`/proc/diskstats`、`/proc/net/dev`；无外部采集器依赖。
- **主机维度与语义**：所有指标以 `host_id` 分区（v0.1 为 `local`）；指标按 [data-model.md](data-model.md) §3.5 语义分类处理——gauge（usage/bytes/load）与 rate（吞吐/IO 速率，由累计计数器差分得出）入库 `metric_rollups`，原始 counter 只保留在实时快照/总量中，不直接做 avg/sum 聚合；跨主机/跨维度聚合按指标语义定义（容量/吞吐/进程数 sum，使用率/负载加权 avg 或 avg，峰值 max）。
- **推送/拉取**：server 维持每个主机的事件订阅（`host` topic，事件类型 `host.metrics`，1s 推送或 2s 批量）；Agent 断连后 server 可调用 `host.metrics.range` 回补最近窗口（若可用）；目标主机离线只影响该主机指标并触发 `agent_offline` 评估，不影响 `/readyz` 与其他主机。
- **持久化**：server 将 1 分钟聚合（avg/max/min/last）写入 `metric_rollups`（按 host_id；保留 7 天）；5 分钟聚合保留 30 天；保留任务分批清理。
- **降采样与查询**：查询 1 小时用 1s/10s 实时缓冲或 1m；24 小时用 1m；7 天用 5m/1h；接口限制返回点数（≤ 2000），超出自动降采样；跨主机总览按当前用户主机范围聚合。
- **告警评估**：server 以滑动窗口评估阈值规则（主机选择器见 §12）；数据断档超过阈值窗口时跳过触发并记录原因，恢复后重新评估。
- **开销控制**：采样在 Agent 阻塞线程池/专用阻塞任务执行；磁盘扫描/目录大小统计按需限速；多机指标批量写入并受每主机配额约束。

## 10. 容器、Compose 与应用模板

- **主机作用域**：Docker/Compose 操作以 `host_id` 为目标（Agent 侧执行）；`app_stacks` 记录 `host_id`；Stack 工作目录由 Agent 按自身配置与 stack ID 解析（不存绝对路径到控制面元数据），状态回传 `observed_json`。
- **Docker 适配**：优先通过 Docker Engine Unix Socket `/var/run/docker.sock`（`bollard`）执行容器/镜像/网络/卷管理；Compose 操作通过 `docker compose` CLI（或 compose-go 解析校验后调用 CLI）执行并解析 JSON 输出；所有外部命令不经过 shell 字符串拼接。
- **容器日志**：`container.logs` 支持 tail（默认 200 行）、since、follow（SSE/WS 流 → server 转发）；限制单连接速率与最大持续时间。
- **Compose stack**：每个 stack 对应主机上的受管目录 `/opt/rspanel/stacks/<stack_id>/`（或 Agent 配置的根），保存 `compose.yaml`（模板渲染或用户导入）与 `.env`（敏感值权限 0600，来自密钥引用）；项目名 `rp_<stack_id>`；操作：validate → pull → up -d → 健康检查/状态；down 默认不删数据卷。
- **应用模板**：
  - 模板版本目录包含 `manifest.yaml`（id、name、version、description、categories、min_rspanel_version、variables schema、ports、volumes、healthcheck、permissions/notes、changelog）与 `compose.yaml.tmpl`；可选 `README.md`、图标；v0.1 仅支持内置声明式动作 `restart`（不执行任意宿主脚本）。
  - 渲染使用严格模板引擎（不允许任意代码执行），变量按 schema 校验（类型/范围/正则/枚举/必填/默认值/脱敏），端口冲突与路径冲突在安装前检测。
  - 应用源：采用独立 Git 仓库作为应用商店（官方仓库 + 管理员添加的自定义 Git HTTPS 仓库链接），同步 Job `app-store.sync` 固定 commit 快照、校验索引/文件 SHA-256 与 Ed25519 签名/TOFU 信任后写入 `app_catalog_cache`；失败保留旧快照。完整仓库格式、信任与 API 见 [app-store-repository.md](app-store-repository.md) 与 ADR-0014（ISSUE-045 / N3-4）。
  - 升级：保留数据卷，按模板版本说明执行 compose 变更；失败保留旧容器/日志并提示人工处理；卸载默认 `docker compose down`（保留卷），删除数据需显式确认与二次校验名称。
- **镜像拉取**：超时与取消走 Job；默认不配置第三方镜像加速，管理员在设置中配置 registry mirrors 属于高风险变更（写入 Docker daemon 配置需确认与校验）。

## 11. 插件调用链（WASM）

```mermaid
sequenceDiagram
    autonumber
    participant B as 浏览器（主页面）
    participant IF as iframe（sandbox allow-scripts，opaque origin）
    participant S as RsPanel-server
    participant P as 插件（WASM 组件）
    participant DB as 元数据库 / KV
    participant A as 目标主机 Agent（host_id）
    B->>S: POST /api/v1/plugins/{id}/ui-ticket（当前用户有权限、插件启用）
    S-->>B: 短期 ui_ticket（HMAC，绑定 user+plugin+version+host_id 上下文）
    B->>IF: 加载 /plugin-ui/{id}/{version}/index.html?ticket=...
    IF->>B: postMessage(rpc, host_id, method, payload, requestId)
    B->>S: POST /api/v1/plugins/{id}/rpc（Cookie+CSRF，携带 host_id）
    S->>S: 校验用户权限 + 插件启用 + 插件权限/主机范围（交集）
    S->>P: 调用 handle（fuel/内存/超时限额）
    P->>S: host call（kv/http/notify/capability）
    alt capability 请求
        S->>S: 解析 capability-id 与 scope（all/host/group），校验用户主机权限
        S->>A: 以插件身份代理调用（审计记录 plugin/host_id）
        A-->>S: 结果
    end
    S->>DB: 记录插件调用/能力审计
    S-->>B: 响应
    B->>IF: postMessage(response, requestId)（校验 event.source）
```

- 运行时：`wasmtime` Component Model（WIT 定义 `rspanel:plugin/host@1.0.0` 等接口）；禁用 WASI 文件系统与环境/网络能力，仅暴露受控 host imports；每次调用受限 store，fuel/epoch 超时（默认 5s）、内存上限（默认 64 MiB）、表/实例/栈上限；trap/超限返回 `plugin_error`/`plugin_resource_limit`，不导致 server 崩溃。
- 生命周期：安装校验（包格式、manifest schema、签名策略、ABI 版本、哈希）→ 管理员授权权限（含主机范围）→ 启用；升级需重新确认新增权限；卸载可保留或删除 KV/数据（默认保留）。**签名策略**：未配置信任根时允许未签名包但标记 `unsigned` 并要求管理员显式确认；配置信任根后必须验签，签名无效/未知直接拒绝。
- 权限模型：权限字符串为 `kv`、`log`、`notify`、`http:<origin>`/`http:*`、`capability:<capability-id>@<scope>`（`scope` = `all` / `host:<host_id>` / `group:<host_group_id>`；规范能力 ID 如 `host.metrics.read`、`containers.read`、`sites.read`、`databases.read`，见 [protocols.md](protocols.md) §5 与 [plugin-system.md](modules/plugin-system.md)）。禁止历史写法 `http:outbound:...`、`host:metrics:read`、`capability:container.read`、`capability:containers.list.read`。默认无权限，不开放终端、文件读写、包管理、主机服务变更等高风险能力。
- UI 扩展：唯一静态路由 `GET /plugin-ui/<plugin_id>/<version>/<path>`，不依赖会话 Cookie，通过短时 `ui_ticket` 校验；iframe `sandbox="allow-scripts"`（无 `allow-same-origin`、默认无 `allow-top-navigation`/`allow-forms`），opaque origin；父页面校验 `event.source === iframe.contentWindow`、`pluginId`、`requestId` 与权限（不依赖 `event.origin`）；桥消息携带当前 `host_id`；RPC 仍经 server 权限/插件授权/主机范围校验；不暴露 Cookie/父页面 DOM/本地存储。
- 资源隔离：插件循环/panic/超限只影响该插件调用；连续失败可自动禁用并告警；如需更强隔离，后续评估将插件宿主移入独立进程（当前保留进程内 `rspanel-plugin` 边界）。

## 12. 告警评估与通知

- 评估器周期（默认 15 秒）加载启用规则；规则类型：指标阈值（主机选择器 + 持续窗口 + 比较符）、事件型（登录失败次数、服务异常）、证书到期天数、主机离线（`agent_offline`，按每台主机心跳与宽限期）。规则 `host_selector_json` 支持 `all`/`host:<id>`/`group:<id>`；同一规则维护运行态窗口（内存），重启后从最近数据重建或等待窗口满足。
- 触发：生成 `alert_events`（`host_id` 记录目标主机或空表示全局；`fingerprint = hash(rule_id + host_id + target)` 去重；severity、status=active），写入事件并广播 SSE（带 `host_id`）；冷却期内同 fingerprint 不重复通知（可更新计数）；恢复条件满足时标记 resolved 并可发送恢复通知。
- 通知通道：SMTP（TLS/STARTTLS、认证凭据加密存储）与通用 Webhook（HTTPS 默认、HMAC 签名可选、超时/重试/退避、禁止元数据/环回目标、响应大小与重定向限制）；模板变量白名单渲染，防注入敏感信息；通知正文包含主机名/`host_id`。
- 投递：`alert_events` 与 `alert_deliveries` 记录尝试次数、状态、响应摘要（截断脱敏）；失败按指数退避重试（最多 N 次），不可达不阻塞评估器；测试发送提供独立接口。

## 13. 错误处理与降级策略

| 场景 | 行为 |
|------|------|
| 单个主机 Agent 未启动/断开 | `/readyz` **仍为 200**（控制面就绪）；该主机的依赖 API 返回 `503 host_offline`（Problem Details 带 `host_id`）+ `Retry-After`；其他主机与元数据页面正常；离线主机的 Job 队列暂停/按策略快速失败；后台指数退避重连（≤30s） |
| 元数据库不可用 | server 启动失败退出（由 systemd 重启）；运行中查询失败返回 `503 database_unavailable`（不泄露 SQL）；SQLite 磁盘满/损坏记录明确错误并拒绝写操作，保留只读处理 |
| Agent 调用超时 | 不自动重试非幂等操作；本地/远程 Job 转入 `reconciling`，重连后 `operations.status/list` 对账；只读幂等查询可重试一次；对账超时后 `504 agent_timeout`/`failed(reconcile_timeout)` 并保留日志 |
| 配置校验失败 | 不修改现行配置；返回 `422 config_validation_failed`（Agent 错误 `config_validation_failed`），`errors[]` 含行号/片段；Job 失败 |
| 应用后健康检查失败 | 自动回滚并返回 `apply_failed_rolled_back`；审计记录失败与回滚结果 |
| SSH 变更未确认 | 确认窗口超时/Agent 重启恢复后自动回滚旧配置并 reload；结果记录审计/事件；Server 不可用不影响 Agent 本地回滚 |
| 主机离线/禁用/退役 | 目标主机操作返回 `503 host_offline` / `409 host_disabled` / `409 host_retired`（带 `host_id`）；不影响其他主机与 `/readyz` |
| 磁盘空间/配额不足 | 上传/备份/日志写入前预检；返回 `507 insufficient_storage` 或对应业务错误；清理临时文件 |
| 权限/状态冲突 | `403 forbidden`、`409 conflict`/`operation_conflict`/`stale_operation`；不做隐式重试 |
| 插件超时/超限/崩溃 | 终止本次调用返回 `plugin_error`/`plugin_timeout`/`plugin_resource_limit`，必要时禁用问题插件并告警；server 保持运行 |
| 通知通道失败 | 记录投递失败并重试；告警事件保持 active；不影响 Web 请求 |

**请求追踪**：`request_id` 从入口贯穿到 Agent `meta`、操作日志与审计；`host_id` 贯穿日志/事件/响应；日志查询/审计详情展示两者。**日志脱敏**：字段白名单；`password/token/secret/private_key/authorization/cookie` 等键自动替换为 `[REDACTED]`。

## 14. 并发与一致性

- **server 单实例**：v0.1 及多机基础阶段只允许一个 `rspanel-server` 实例访问元数据库（SQLite 文件锁或数据库锁表）；SQLite 开启 WAL、`busy_timeout`、单写连接池（写池 1）+ 多读连接池；长查询/重任务不占用写事务。
- **事务**：元数据写操作在单个短事务完成；Agent 调用不持事务；Job 状态更新使用条件更新（`WHERE status = ?`）防止并发覆盖；审计与业务写同事务（关键写操作强一致，失败回滚）。
- **Job 锁与围栏**：按 `host_id + target` 串行、按主机/全局 kind 并发上限；调度器领取使用条件 UPDATE + 进程内队列（单进程）；`operation_id`/`fencing_token` 防止 Server 重试/分区后旧操作覆盖新操作；Agent 操作日志支持重连对账。
- **内存状态**：会话、限速计数、SSE 订阅、按主机能力缓存为进程内状态；重启丢失可接受（SSE 重连、能力重新探测）。插件 KV 持久化在数据库；Agent 关键恢复状态（操作日志、SSH 待确认事务）持久化在 root 0600 文件。
- **背压**：SSE/WS 每连接缓冲上限，慢消费者丢弃可丢弃事件（指标/日志行）或断开（终端）；Job 日志写入批量合并；上传/下载流式背压；Gateway 每主机/每连接流控。
