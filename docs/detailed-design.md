# rspanel 详细设计

本文描述 rspanel 关键流程、状态机、并发控制、错误处理与降级策略。系统结构与模块边界见 [architecture.md](architecture.md)；各模块的接口/数据/验收细节见 [modules/README.md](modules/README.md)；线协议见 [protocols.md](protocols.md)。

> 约定：除特别说明外，涉及时间的持久化字段均为 UTC epoch 毫秒（`i64`），API 输出为 RFC 3339 字符串；资源 ID 为 UUID v7（小写带连字符字符串）。

## 1. 启动与首次初始化

### 1.1 进程启动

1. systemd 启动 `rspanel-agent.service`（`root`）：读取 `/etc/rspanel/agent.toml` → 探测系统能力（包管理器、systemd、防火墙后端、Web 服务器、容器引擎等）→ 校验受管目录权限 → 绑定 UDS `/run/rspanel/agent.sock`（权限 0660 `root:rspanel`）→ 注册能力清单 → 进入服务循环。
2. systemd 启动 `rspanel-server.service`（`rspanel`）：读取 `/etc/rspanel/server.toml` 与主密钥文件 → 初始化日志/指标 → 连接元数据库并执行迁移（`migrate` 权限内建，失败则退出并记录）→ 加载插件清单（未启用/校验失败的不加载）→ 启动 Job 调度器与告警评估器 → 连接 Agent（失败不阻塞启动，仅标记 `agent_unavailable`）→ 监听 `127.0.0.1:7080`（默认）。
3. `/readyz`：数据库可访问且 Agent 握手成功才返回 `200`；否则返回 `503` 并附组件状态；`/healthz` 只表示进程可响应。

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

- 令牌格式：`rsp_<token_id>_<secret>`（前缀用于识别与审计，secret 仅创建时返回一次）；数据库保存 secret 的哈希与 token 元数据（名称、创建人、scope、过期时间、最后使用时间、撤销时间）。
- 校验：Bearer 认证 → 哈希比对（恒定时间）→ 检查过期/撤销/用户状态 → 权限集 = `用户角色权限 ∩ token.scope`；敏感操作（查看凭据、终端、用户管理）需要显式 scope，不会被默认授予。
- 审计记录 token id 前缀，不记录明文 token。

## 3. 请求处理链与权限校验

中间件顺序（从外到内）：

1. `SetRequestId`：读取/生成 `X-Request-Id`（UUID v7），写入 response header 与 tracing span。
2. `AccessLog`：记录 method/path/status/latency/request_id；不记录 body 与 Cookie/Authorization。
3. `SecurityHeaders`：`X-Content-Type-Options: nosniff`、`X-Frame-Options: DENY`、`Referrer-Policy: no-referrer`、CSP（前端页面与插件 iframe 分开策略）、`Cache-Control: no-store`（API）。
4. `RateLimit`：对登录、终端创建、文件上传、Agent 代理调用等设置独立限额。
5. `Auth`：Cookie 会话 或 Bearer API Token；解析出 `AuthContext { user_id, username, roles, permissions, session_id?, token_id?, csrf_token? }`。
6. `Csrf`：Cookie 认证的非安全方法校验 `X-Rspanel-CSRF`；同时校验 `Origin`/`Referer` 与 `Host` 一致（同源）。
7. `RequirePermission("<perm>")`：路由级权限检查；Service 内做资源级/状态级检查（例如目标站点存在、版本兼容、危险操作确认字段）。
8. Handler → Service。

**错误模型**：所有 API 错误使用 RFC 9457 Problem Details（`application/problem+json`）：

```json
{
  "type": "https://rspanel.dev/problems/agent-unavailable",
  "title": "Agent is unavailable",
  "status": 503,
  "detail": "Host agent is not reachable",
  "code": "agent_unavailable",
  "request_id": "0190f3c4-...",
  "errors": [{ "field": "port", "code": "out_of_range", "message": "must be 1..=65535" }]
}
```

- 字段校验用 `errors[]`；`detail` 面向调用者但不得泄露内部路径、密钥或 SQL；内部错误映射表集中在 `rspanel-server::api::error`。
- 权限不足统一 `403 forbidden`（不区分“资源不存在但无权访问”时可返回 `404` 防枚举）；未认证 `401 unauthorized`；限流 `429` + `Retry-After`。
- 幂等：创建类 POST 支持可选 `Idempotency-Key` 头；同一用户 + 路由 + key 在 24 小时内返回首次结果/Job（存储于元数据库 `idempotency_keys` 表，短保留）。

## 4. Agent RPC 调用设计

### 4.1 调用链

`rspanel-agent-client` 封装 UDS HTTP 连接池（hyper over UnixStream）：

- 一元调用：`POST /rpc/v1`，JSON-RPC 2.0 请求体 `{ "jsonrpc":"2.0", "id":"<uuid>", "method":"fs.list", "params": {...}, "meta": {"request_id":"...","actor":{...},"job_id":"..."} }`；响应 `result` 或 `error { code, message, data }`。
- 超时：按方法类别配置（查询 5s、文件元数据 10s、系统安装类默认 30s 或由 Job 执行走流式不设短超时）；网络断开自动重连一次（仅对幂等只读方法）。
- 错误映射：Agent 返回稳定业务错误码（如 `permission_denied`、`not_found`、`invalid_argument`、`path_outside_scope`、`config_validation_failed`、`dependency_missing`、`operation_conflict`、`not_supported`、`internal`），server 映射为相应 HTTP 状态与 Problem `code`；未知错误记录日志并包装为 `agent_error`。
- 审计上下文：server 在 `meta` 传递 request_id/actor/job_id；Agent 记录 `tracing` 日志，不自行写业务审计表。敏感参数（密码、token、私钥）在日志中标记为 `redacted`。

### 4.2 能力发现与版本协商

- `GET /health/v1` 返回 `{ protocol:"v1", agent_version, host_id, boot_id, capabilities: { "host": {...}, "pkg": {"manager":"apt"}, ... } }`。
- server 启动和重连时拉取能力清单并缓存；能力不满足时前端禁用相关入口并提示（而不是运行时报错）。
- 协议主版本不一致时拒绝调用并记录（server 与 agent 由同包安装，升级时应同步重启）。

## 5. 长任务（Job）设计

### 5.1 状态机

```mermaid
stateDiagram-v2
    [*] --> queued
    queued --> running: 调度器领取
    queued --> cancelled: 用户取消/超时
    running --> succeeded: 全部步骤完成
    running --> failed: 步骤失败/超时/Agent错误
    running --> cancelling: 请求取消
    cancelling --> cancelled: 确认停止
    cancelling --> failed: 取消失败
    failed --> queued: 人工重试（生成新 attempt）
    succeeded --> [*]
    cancelled --> [*]
    failed --> [*]
```

- 字段：`id`（UUIDv7）、`kind`（如 `sites.apply`、`apps.install`、`databases.install`、`pkg.install`）、`target_type/target_id`、`params_json`（脱敏后的展示参数；敏感参数仅存 secret 引用）、`status`、`attempt`、`progress`（0–100 或 `null`）、`message`、`created_by`、`created_at`、`started_at`、`finished_at`、`error_json`、`idempotency_key`。
- **并发限制**：按 `kind`/能力类别设置并发（如包安装/数据库安装全局 1；容器拉取 2；站点 apply 按站点串行）；同一目标（`target_type+target_id`）存在未完成冲突 Job 时，新请求返回 `409 operation_conflict` 或按模块约定返回现有 Job。
- **取消**：取消写入取消标志并通知 Agent（若支持）；不可中断的步骤等待完成或标记 `cancelling`；最终状态以 Agent 确认/超时为准。取消也写审计。
- **崩溃恢复**：server 启动时将 `running/cancelling` 且超过租约时间（`lease_expires_at`）的 Job 标记为 `failed`（`reason=interrupted`），并记录审计；未开始的 `queued` 可按策略重新入队（幂等 kind）。Agent 侧无状态 Job 执行记录，只保留短期运行上下文。
- **进度与日志**：Agent 通过流式事件发送 `progress` 与 `log` 行；server 对日志按批次写库（如每 200ms 或 64KB flush）并广播 SSE；单 Job 日志上限（默认 2 MiB / 5000 行，可配置，超出截断并标注），保留 14 天后清理。
- **事务与副作用**：创建 Job 与审计同事务；Job 执行器在事务外调用 Agent；终态更新与完成审计同事务。失败时保存结构化 `error_json`，前端可展示摘要与日志尾部。

### 5.2 调度与执行

- 进程内调度器（tokio）从数据库拉取 `queued`（单实例部署；SQLite 单写者；未来多实例需引入 DB 锁/主备，当前不支持多 server 实例并写，启动时以文件锁/数据库锁阻止多实例）。
- 每个 Job 一个异步任务执行 `kind` 对应的编排函数（在 `rspanel-server` 的应用服务/Job 处理器中），调用 Agent RPC；步骤函数记录 step 名称、日志与结果，任何步骤返回错误即失败并执行必要的补偿（如回滚配置由 Agent 的原子应用接口内部完成）。
- 通用步骤结果结构：`{ step, status, message, output? }`，可作为 `job_steps` 或合并进日志/事件以简化表结构（M1 实现决定，文档约定对外事件包含 step 信息）。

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
- **sshd**：修改端口/认证选项时写入 `/etc/ssh/sshd_config.d/`（或受控 include 片段前先检测支持情况）；`sshd -t` 校验；应用后延迟确认窗口（默认 60 秒）内要求管理员确认“连接正常”，否则自动恢复旧配置并 reload；Web 界面明确提示新端口与防火墙放行要求，并避免在未放行新端口时关闭旧端口（或自动提示先加规则）。
- **防火墙**：修改前保存规则快照；批量规则变更以一次事务性 apply 执行；启用/重载失败自动恢复；对可能断开当前管理连接的操作提示风险并要求确认。
- **期望状态与观察状态**：模块保存 `desired_hash` 与最近 `observed_hash`/`observed_at`；server 元数据记录配置版本，Agent 返回实际状态；不一致时 UI 显示“配置漂移”，允许一键重新应用（重新走校验与回滚）。

## 7. 终端会话设计

```mermaid
sequenceDiagram
    autonumber
    participant B as 浏览器（xterm.js）
    participant S as rspanel-server
    participant A as rspanel-agent
    participant P as PTY / Shell
    B->>S: POST /api/v1/terminal/sessions {shell?, cols, rows, cwd?}
    S->>S: 鉴权 terminal:use + 限流 + 创建 session 记录 + 审计
    S->>A: terminal.open {cols, rows, shell, env_policy}
    A->>P: forkpty(shell, 受控 env, 默认 cwd)
    A-->>S: {stream_id}
    S-->>B: {id, ws_url}
    B->>S: WebSocket /api/v1/ws/terminal/{id}（Cookie + Origin 校验）
    S->>A: WebSocket /ws/v1/terminal/{id}
    B->>S: 二进制帧（stdin）、文本帧 {type:"resize",cols,rows}
    S->>A: 转发（不解释 stdin 内容）
    P-->>A: stdout/stderr → 输出缓冲 + 流
    A-->>S: 二进制帧（stdout/stderr）
    S-->>B: 二进制帧
    B->>S: 关闭 / 超时
    S->>A: terminal.close；A 终止进程组并回收 PTY
```

- **权限**：需要 `terminal:use`；每次创建/关闭写审计（记录用户、会话 ID、来源 IP、shell、调整尺寸与持续时长，不记录按键内容）。默认空闲超时 30 分钟、最长 8 小时（可配置）。
- **隔离与限制**：每个会话独立 PTY；输出环形缓冲上限（如 256 KiB/会话，用于重连回放/初始画面）；单用户并发会话上限（默认 5）；写回压超过阈值时暂缓读取 PTY，避免内存膨胀。
- **认证**：WS 握手校验会话 Cookie、`Origin` 同源与终端 session 所属用户；不接受 URL query 中的长期 token。
- **终端尺寸/编码**：xterm.js 负责显示与键盘编码；Agent 只透传字节与 `TIOCSWINSZ`。终端 UTF-8 编码按环境配置。
- **审计与合规**：默认不开启按键录制；如后续增加会话录制，需显式开启、加密存储并受独立权限控制。

## 8. 文件操作与传输

- **路径安全**：所有路径参数相对于允许的根（默认 `/`，但必须是绝对路径规范化后的目标）；拒绝 `..` 逃逸、空字节与非法控制字符；解析并拒绝经由符号链接跳出允许范围的路径（使用 `openat2`/`cap-std` 能力模型逐级打开；对不支持的系统调用组合使用 `O_NOFOLLOW` 逐段验证）；删除/重命名等操作不跟随最终符号链接目标。
- **列表**：分页/上限（如单目录最多返回 2000 项 + 截断标志）；返回类型、大小、权限、mtime、owner/group（可选 uid/gid 解析）。不跟随损坏链接导致失败。
- **读取/编辑**：`files.read` 带字节范围与上限；文本编辑仅允许 ≤ 2 MiB 的 UTF-8/可检测文本（超过则只支持下载或流式查看）；写入先写临时文件（同目录，0600）→ fsync → 原子 rename，保留原权限/属主；可选乐观锁（mtime + size + sha256，冲突返回 `409 file_changed`）。
- **上传/下载**：HTTP 流式转发（分块，不整文件入内存）；上传大小上限可配（默认 2 GiB，分块/断点续传不要求 v0.1）；临时文件位于受管临时目录（0700），失败或取消清理；下载支持 Range（用于媒体/大文件）与 ETag；Content-Disposition 文件名做头注入清洗。
- **归档**：压缩/解压限制条目数、总大小与压缩比（防 zip bomb）；解压前校验所有路径落在目标目录内，拒绝绝对路径与 `..`；保留权限但拒绝 setuid/setgid 位（或按配置清理）。
- **审计**：写操作、下载敏感路径、修改权限、删除等写审计；审计详情记录目标路径与结果，不记录文件内容。

## 9. 监控采样与历史数据

- **Agent 采集**：1 秒高频采样 CPU/内存/交换/网络/磁盘/负载/进程数/磁盘 I/O，维护内存环形缓冲（默认 60 秒 1s 粒度 + 5 分钟 1m 粒度）；通过 `/proc`、`/sys`、`/proc/diskstats`、`/proc/net/dev` 读取；无依赖外部采集器。
- **推送/拉取**：server 维持 Agent 事件 SSE 订阅（`host.metrics` 主题，1s 推送或 2s 批量）；Agent 暂时断连后 server 可调用 `host.metrics.range` 回补最近窗口（若可用）。
- **持久化**：server 将 1 分钟聚合（avg/max/min）写入 `metric_rollups`（保留 7 天）；5 分钟聚合保留 30 天；更高层 1 小时聚合可选。保留任务由 server 后台定时清理（分批删除，避免长事务锁库）。
- **降采样**：查询 1 小时用 1s/10s 实时缓冲或 1m；24 小时用 1m；7 天用 5m/1h。接口限制返回点数（如 ≤ 2000），超出自动降采样。
- **告警评估**：server 以滑动窗口评估阈值规则；数据断档超过阈值窗口时跳过触发并记录原因，恢复后重新评估。
- **开销控制**：采样在 Agent 的阻塞线程池/专用阻塞任务中执行，不在异步运行时主线程做重 I/O；单进程磁盘扫描/目录大小统计按需触发并限速。

## 10. 容器、Compose 与应用模板

- **Docker 适配**：优先通过 Docker Engine Unix Socket `/var/run/docker.sock`（`bollard`）执行容器/镜像/网络/卷管理；Compose 操作通过 `docker compose` CLI（或 compose-go 解析校验后调用 CLI）执行，解析 JSON 输出；所有外部命令不经过 shell 字符串拼接。
- **容器日志**：`container.logs` 支持 tail（默认 200 行）、since、follow（SSE/WS 流 → server 转发）；限制单连接速率与最大持续时间。
- **Compose stack**：每个 stack 对应受管目录 `/opt/rspanel/stacks/<stack_id>/`（或配置的根），保存 `compose.yaml`（由模板渲染或用户导入）与 `.env`（敏感值权限 0600，来自密钥存储或以文件引用）；项目名 `rp_<stack_id>`；操作：validate → pull → up -d → 健康检查/状态；down 默认不删数据卷。
- **应用模板**：
  - 模板版本目录包含 `manifest.yaml`（id、name、version、description、categories、min_rspanel_version、variables schema、ports、volumes、healthcheck、permissions/notes、changelog）与 `compose.yaml.tmpl`；可选 `README.md`、图标与 `actions/` 声明式操作（不执行任意宿主脚本；v0.1 仅支持内置动作如 `restart`、`backup` 预留）。
  - 渲染使用严格模板引擎（不允许任意代码执行），变量按 schema 校验（类型/范围/正则/枚举/必填/默认值/脱敏），端口冲突与路径冲突在安装前检测。
  - 应用源：v0.1 内置随包模板 + 管理员可添加外部仓库索引（HTTPS + 签名校验 + 版本固定）；安装记录保存模板 ID/版本、变量快照（敏感变量只存引用）、stack 映射。
  - 升级：保留数据卷，按模板版本迁移说明执行 compose 变更；失败保留旧容器/日志并提示人工处理；卸载默认 `docker compose down`（保留卷），删除数据需显式确认与二次校验名称。
- **镜像拉取**：超时与取消走 Job；默认不配置第三方镜像加速，管理员可在设置中配置 registry mirrors（写入 Docker daemon 配置属于高风险变更，需确认与校验）。

## 11. 插件调用链（WASM）

```mermaid
sequenceDiagram
    autonumber
    participant B as 浏览器
    participant S as rspanel-server
    participant P as 插件（WASM 组件）
    participant DB as 元数据库 / KV
    participant A as rspanel-agent
    B->>S: 加载插件页面（iframe 沙箱）
    B->>S: 插件 API 请求 /api/v1/plugins/{id}/rpc
    S->>S: 校验用户权限 + 插件已启用 + 插件权限授权
    S->>P: 调用导出函数（输入 JSON/CBOR，燃料/时间/内存限额）
    P->>S: host call（KV 读写 / HTTP / 通知 / 能力请求）
    alt 需要宿主能力（如读取主机状态）
        S->>A: 以插件身份代理调用（校验授权 scope）
        A-->>S: 结果
    end
    S->>DB: 记录插件调用/能力审计（按策略）
    S-->>B: 响应
```

- 运行时：`wasmtime` Component Model（WIT 定义 `rspanel:plugin/host@1.0.0` 等接口）；禁用 WASI 文件系统与网络能力，仅暴露受控 host imports；每次调用新建/复用受限 store，设置 fuel/epoch 超时、内存上限（默认 64 MiB）、表/实例/栈上限。
- 生命周期：安装校验（包格式、manifest schema、签名、ABI 版本、哈希）→ 授权权限 → 启用；升级需重新确认新增权限；卸载可保留或删除 KV/数据。
- 权限模型：manifest 声明 `permissions: [ ... ]`（如 `kv`, `http:outbound:api.example.com`, `notify`, `host:metrics:read`, `capability:container.read`）；管理员安装/升级时显式授予；运行时逐次校验，拒绝记录审计。默认不授予任何能力，不开放 `terminal`、`files:write` 等高风险能力给普通插件。
- UI 扩展：插件提供静态 `ui/` 资源，经 server 在独立路由下提供并置于 sandbox iframe（`sandbox="allow-scripts"` 且独立 origin 规划，不使用 `allow-same-origin`）；通过 `postMessage` 桥接受限 API（获取当前用户/语言、调用插件 RPC、订阅插件事件）；所有 RPC 仍经 server 权限与插件授权双重校验。
- 资源隔离：插件循环/panic/内存超限只影响该插件调用，不导致 server 崩溃；如需更强隔离，后续可将插件宿主移入独立进程（当前设计保留进程内 `rspanel-plugin` 边界）。

## 12. 告警评估与通知

- 评估器周期（默认 15 秒）加载启用规则；规则类型：指标阈值（持续窗口、比较符）、事件型（登录失败次数、服务异常、证书到期天数）、主机离线（心跳超时，未来多节点）。同一规则维护运行态窗口（内存）；重启后从最近数据重建或等待窗口满足。
- 触发：生成 `alert_events`（fingerprint 去重、severity、status=active），写入事件并广播 SSE；冷却期内同 fingerprint 不重复通知（可更新计数）；恢复条件满足时标记 resolved 并可选发送恢复通知。
- 通知通道：SMTP（TLS/STARTTLS、认证凭据加密存储）与通用 Webhook（HMAC 签名可选、自签、超时/重试/退避、响应状态记录）；模板变量白名单渲染，防止注入敏感信息。
- 投递：`notifications`/`deliveries` 表记录尝试次数、状态、响应摘要（截断脱敏）；失败按指数退避重试（最多 N 次），不可达不阻塞评估器；测试发送提供独立接口。

## 13. 错误处理与降级策略

| 场景 | 行为 |
|------|------|
| Agent 未启动/断开 | `/readyz` 503；依赖 Agent 的 API 返回 `503 agent_unavailable` + `Retry-After`；已认证页面仍可浏览元数据（站点登记、用户、审计、设置），操作按钮禁用并提示；后台指数退避重连（≤30s） |
| 元数据库不可用 | server 启动失败退出（由 systemd 重启）；运行中查询失败返回 `503 database_unavailable`（不泄露 SQL）；SQLite 磁盘满/损坏记录明确错误并拒绝写操作，保留只读处理 |
| Agent 调用超时 | 不自动重试非幂等操作；返回 `504 agent_timeout`；Job 标记失败并保留日志；幂等只读可重试一次 |
| 配置校验失败 | 不修改现行配置；返回 `422 config_validation_failed`，`errors[]` 含行号/片段；Job 失败 |
| 应用后健康检查失败 | 自动回滚并返回 `apply_failed_rolled_back`；审计记录失败与回滚结果 |
| 磁盘空间/配额不足 | 上传/备份/日志写入前预检；返回 `507 insufficient_storage` 或对应业务错误；清理临时文件 |
| 权限/状态冲突 | `403 forbidden`、`409 conflict`/`operation_conflict`；不做隐式重试 |
| 插件超时/超限/崩溃 | 终止本次调用返回 `plugin_error`/`plugin_timeout`，必要时禁用问题插件并告警；server 保持运行 |
| 通知通道失败 | 记录投递失败并重试；告警事件保持 active；不影响 Web 请求 |

**请求追踪**：`request_id` 从入口贯穿到 Agent `meta` 与审计；日志查询/审计详情展示 request_id，便于排障。**日志脱敏**：日志字段白名单；对 `password/token/secret/private_key/authorization/cookie` 等键自动替换为 `[REDACTED]`。

## 14. 并发与一致性

- **server 单实例**：v0.1 只允许一个 `rspanel-server` 实例访问元数据库（SQLite 文件锁或数据库锁表）；SQLite 开启 WAL、`busy_timeout`、单写连接池（写池 1）+ 多读连接池；长查询/重任务不占用写事务。
- **事务**：元数据写操作在单个短事务完成；Agent 调用不持事务；Job 状态更新使用条件更新（`WHERE status = ?`）防止并发覆盖；审计与业务写同事务（失败回滚一并回滚或按约定 best-effort，关键写操作强一致）。
- **Job 锁**：同一目标串行、按 kind 并发上限；调度器领取任务使用条件 UPDATE 或进程内队列（单进程）；重启恢复按租约处理。
- **内存状态**：会话、限速计数、SSE 订阅、Agent 能力缓存为进程内状态；重启丢失可接受（限速重置、SSE 重连、能力重新探测）。插件 KV 持久化在数据库。
- **背压**：SSE/WS 每连接缓冲上限，慢消费者丢弃可丢弃事件（指标/日志行）或断开（终端）；Job 日志写入批量合并；上传/下载流式背压。
