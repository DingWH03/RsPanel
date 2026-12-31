# RsPanel 架构说明

本文描述 RsPanel 的系统分层、进程与权限拓扑、Cargo workspace 边界、前后端结构、数据归属与核心数据流；多机/远程 Agent 扩展的完整设计见 [multi-host.md](multi-host.md)，关键决策见 [adr/README.md](adr/README.md)，接口与流程见 [protocols.md](protocols.md)、[detailed-design.md](detailed-design.md) 与 [modules/README.md](modules/README.md)。

> 当前为文档基线（v0.1.0），代码尚未实现；本文定义的边界是 M1 起实现与评审的基线。v0.1 只启用本地 `local` 主机与 UDS 传输，但数据模型、API、协议与依赖边界从开始就保留 `host_id` 与远程传输扩展点。

## 1. 架构目标与约束

- **单机优先、多机可演进**：v0.1 只接入本机 Agent（Unix Domain Socket），元数据中预置 `host_id = local`；多机阶段（[multi-host.md](multi-host.md)）在单控制面内增加 Agent Gateway，远程 Agent **不监听入站 TCP**，仅主动出站 mTLS 连接 Gateway，复用同一能力/协议语义。不引入多控制面高可用与分布式协调复杂度。
- **非特权控制面 + 特权执行面**：`rspanel-server` 以系统用户 `rspanel` 运行；`rspanel-agent` 以 root 运行；本地 Agent 不监听 TCP，仅暴露受保护的本地 Unix Socket；远程 Agent 只出站连接 Gateway。
- **可替换存储**：默认 SQLite（WAL），仓储 trait 与按方言拆分的迁移支持 PostgreSQL / MySQL。
- **前后端契约化**：浏览器 API 使用 REST + OpenAPI；实时事件走 SSE；终端走 WebSocket；前端类型由 OpenAPI 生成，不手写重复契约。
- **统一主机上下文**：所有宿主作用域实体、API、Job、审计、告警、事件、终端/文件会话与插件能力携带/校验 `host_id`；控制面元数据不保存受管宿主绝对路径（由 Agent 解析并回传观察值）。
- **安全与审计内建**：鉴权、RBAC（含主机范围预留）、CSRF、审计在 server 侧；Agent 侧做能力白名单与参数校验；敏感数据加密与脱敏是全链路约束；单控制面信任根与边界见 [multi-host.md](multi-host.md) §6 与 [security-model.md](security-model.md)。
- **文档驱动**：模块边界、协议、数据模型、权限常量与安全默认值先写入文档/ADR，再进入实现与测试。

## 2. 系统总览

```mermaid
flowchart TB
    subgraph Client["浏览器 / 自动化客户端"]
        UI["React SPA<br/>REST + SSE + WebSocket"]
        CLI["CI / 脚本<br/>API Token"]
    end

    subgraph Host["控制面主机（systemd，单 server 实例）"]
        RP["反向代理（可选）<br/>Caddy / Nginx + HTTPS"]
        subgraph ServerProc["rspanel-server（用户 rspanel，非特权）"]
            API["axum HTTP API / OpenAPI<br/>/api/v1（host_id 上下文）"]
            STATIC["内嵌 SPA 静态资源"]
            AUTH["认证 / RBAC(主机范围) / CSRF<br/>会话与 API Token"]
            JOBS["Job 队列（按主机/kind）/ 事件总线"]
            PLUG["WASM 插件宿主<br/>wasmtime + host ABI + UI ticket"]
            ALERT["告警评估与通知"]
            STORE["仓储层<br/>rspanel-storage"]
            REG["AgentRegistry<br/>AgentTransport 抽象"]
            GW["Agent Gateway（M7）<br/>mTLS 7443 / 连接注册 / 多路复用"]
        end
        DB[("元数据库<br/>SQLite 默认 / PostgreSQL / MySQL")]
        subgraph LocalAgent["本地 rspanel-agent（root，仅 UDS）"]
            RPC["UDS HTTP RPC / SSE / WS<br/>能力注册与参数校验<br/>操作日志/围栏"]
            MODS["host / files / terminal / pkg / sites / database / container / security"]
        end
        SYS["宿主系统<br/>systemd / 包管理器 / 服务 / 配置 / 容器"]
    end
    subgraph Remote["远程主机（M7+ 多机）"]
        RA["rspanel-agent（root）<br/>仅出站 mTLS WSS，不监听入站端口"]
        RHS["远程宿主系统"]
    end

    UI -->|HTTPS| RP --> API
    CLI -->|HTTPS| RP
    API --- STATIC
    API --> AUTH --> JOBS
    API --> STORE --> DB
    API --> ALERT --> STORE
    API --> PLUG
    API --> REG
    REG -->|UnixSocketTransport| RPC
    REG -->|GatewayTransport（经 GW）| GW
    GW -.->|出站 mTLS 多路复用| RA
    RPC --> MODS --> SYS
    RA --> RHS
```

### 2.1 进程与权限模型

| 进程/组件 | 运行身份 | 监听 | 职责 | 明确禁止 |
|-----------|----------|------|------|----------|
| `rspanel-server` | 系统用户 `rspanel:rspanel`（无登录、无 sudo、不在 docker 组） | `127.0.0.1:7080`（默认；可配置） | 静态 SPA、REST API、SSE/WS 入口、认证/RBAC、业务编排、Job 状态、元数据库、审计、告警、插件宿主、AgentRegistry | 以 root 运行、直接执行特权系统命令、直接读取任意宿主文件、直接操作 systemd/包管理器、依赖特权领域 crate |
| `rspanel-agent`（本地） | `root` | 仅 Unix Socket `/run/rspanel/agent.sock`（目录 `/run/rspanel` 0750 `root:rspanel`，socket 0660） | 能力注册、参数校验、受控系统操作、指标采集、PTY、文件流、配置校验/回滚、维护最小操作日志与待确认事务 | 监听网络端口、访问业务数据库、保存用户密码/业务审计主数据、执行未声明任意 shell 命令 |
| `rspanel-agent`（远程，M7+） | `root` | 不监听入站端口；仅主动出站连接 Gateway `wss://<gateway>:7443/agent/v1/connect`（TLS 1.3 + mTLS） | 与本地 Agent 相同的受控能力、证书身份（`urn:rspanel:host:<host_id>`）、心跳、操作围栏、注册/轮换 | 入站监听、共享静态口令认证、无 mTLS 裸 TCP、访问控制面元数据库 |
| Agent Gateway（server 内子系统，规划 crate `rspanel-gateway`） | 随 server 进程（非特权）或按 M7 安全评审拆为受限进程 | `0.0.0.0:7443`（仅启用多机时；mTLS） | 注册/审批接口、mTLS 校验与吊销检查、连接注册表、多路复用帧、流控/限流、主机心跳 | 普通 HTTP 反向代理暴露、省略证书/SAN 校验 |
| `rspanel-ctl` | 管理员（sudo/root）或只读查询用户 | 无 | 生成一次性 setup token、重置管理员密码、导出诊断/OpenAPI、验证配置、Agent 注册辅助、运维 | 绕过 server 业务鉴权直接修改业务数据（明确应急子命令除外） |

**启动顺序**：`rspanel-agent` 先启动（本地模式下由 tmpfiles 创建的 `/run/rspanel` 0750 `root:rspanel` 已存在）并绑定 UDS；`rspanel-server` 启动后检查元数据库、加载插件、启动 Job 调度器与告警评估器、连接本地 Agent（失败不阻塞启动）。`/readyz` 只表示控制面就绪（数据库迁移完成、调度器/事件总线/插件管理器运行、Gateway 配置有效若启用），**不因单个 Agent/主机离线而失败**；主机健康通过 `/api/v1/hosts` 与 `/api/v1/hosts/{host_id}/health` 查询。

**多机扩展**：远程 Agent 认证、注册/审批、证书轮换/吊销、Gateway 多路复用协议、主机生命周期、版本协商与滚动升级、`host_id` 数据/API 约定详见 [multi-host.md](multi-host.md) 与 ADR-0013。业务层只依赖 `AgentRegistry` + `AgentTransport`，不感知 UDS 或 Gateway 细节。

## 3. Cargo Workspace 与边界

```text
crates/
├── rspanel-core            # 纯领域类型、错误、配置结构、ID/时间、权限常量、HostId；无 I/O
├── rspanel-proto           # 浏览器 API DTO、Agent RPC/Gateway 帧模型、事件、插件 manifest、能力目录、utoipa schema
├── rspanel-storage         # 仓储 trait + SQLite/PostgreSQL/MySQL 实现 + 迁移 + 密钥信封存储
├── rspanel-agent-client    # Server 侧 Agent 客户端：AgentTransport（UDS / Gateway）、超时/重试/能力缓存
├── rspanel-gateway         # M7：Agent Gateway（注册/审批、mTLS 校验、连接注册表、多路复用、限流）
├── rspanel-host            # 主机信息、指标采集、进程与 systemd 服务管理
├── rspanel-fs              # 能力受限文件操作、路径校验、归档、流式传输
├── rspanel-terminal        # PTY 会话管理、输出缓冲、窗口调整、会话生命周期
├── rspanel-pkg             # 包管理适配：apt/dnf/pacman（安装、查询、校验）
├── rspanel-sites           # Nginx/OpenResty 配置模型、渲染、校验、reload、回滚、ACME
├── rspanel-database        # MySQL/PostgreSQL/Redis 生命周期、账号/权限、连通性检查
├── rspanel-container       # Docker/Compose 适配、应用模板渲染与生命周期编排
├── rspanel-security        # 防火墙后端、SSH 加固（持久化回滚事务）、fail2ban、安全基线检查
├── rspanel-alerts          # 告警规则评估（主机选择器）、通知通道（SMTP/Webhook）与投递
├── rspanel-plugin          # WASM Component 插件宿主、manifest、权限/主机范围、KV、UI ticket/桥
├── rspanel-scheduler       # 计划任务与备份（v0.2，预留 crate 接口）
├── rspanel-agent           # root 守护进程：组合领域模块；本地 UDS 服务 + 远程出站 mTLS 客户端
├── rspanel-server          # 非特权服务：HTTP/WS/SSE、业务服务、存储、告警、插件宿主、Registry/Gateway
└── rspanel-ctl             # 管理 CLI（setup-token、reset-admin、doctor、export-openapi、agent enroll 等）
web/                        # React + TypeScript 前端（独立 package，pnpm）
config/                     # 开发配置模板（真实 *.toml 忽略）
packaging/                  # deb/rpm/pacman、agent-only 包、systemd units、sysusers/tmpfiles、脚本
```

### 3.1 依赖方向与禁止项

```mermaid
flowchart LR
    CORE["rspanel-core"]
    PROTO["rspanel-proto"]
    STOR["rspanel-storage"]
    CLI["rspanel-ctl"]
    AGENT["rspanel-agent"]
    SERVER["rspanel-server"]
    ACLIENT["rspanel-agent-client"]
    GW["rspanel-gateway"]
    FEAT["host / fs / terminal / pkg / sites / database / container / security"]
    ALERTS["rspanel-alerts"]
    PLUGIN["rspanel-plugin"]
    SCHED["rspanel-scheduler (v0.2)"]

    PROTO --> CORE
    STOR --> CORE
    STOR -. "DTO 映射（可选）" .-> PROTO
    FEAT --> CORE
    FEAT --> PROTO
    ALERTS --> CORE
    ALERTS --> PROTO
    PLUGIN --> CORE
    PLUGIN --> PROTO
    ACLIENT --> PROTO
    GW --> PROTO
    AGENT --> FEAT
    AGENT --> PROTO
    AGENT --> CORE
    SERVER --> CORE
    SERVER --> PROTO
    SERVER --> STOR
    SERVER --> ACLIENT
    SERVER --> GW
    SERVER --> ALERTS
    SERVER --> PLUGIN
    SERVER --> SCHED
    CLI --> CORE
    CLI --> PROTO
```

规则：

1. **`rspanel-server` 不依赖任何特权领域 crate**（`host/fs/terminal/pkg/sites/database/container/security`）；只能通过 `rspanel-agent-client` + `rspanel-proto` 调用 Agent，多机经 `rspanel-gateway`。编译依赖图是权限边界的静态保障。
2. **领域 crate 不被编译进 server**；由 `rspanel-agent` 组合，通过 `rspanel-proto` 共享 RPC/事件/能力模型。
3. **`rspanel-core` 无 I/O 与运行时依赖**；`rspanel-proto` 是唯一线协议定义地（浏览器 DTO、Agent RPC、Gateway 帧、事件、插件 manifest、能力目录、`utoipa` schema）；禁止在 handler/agent 模块私自定义同名协议结构。
4. 前端不直接依赖 Rust 代码；TypeScript 类型由导出的 OpenAPI 生成。

## 4. 后端分层

```text
HTTP / WS / SSE 入口（axum router）
        │
中间件链：request_id → 访问日志 → 安全响应头 → 限流 → 认证 → CSRF → RBAC（含 host 范围）→ 主机上下文解析
        │
Handler（rspanel-server/src/api/handler/*）：参数提取、DTO 校验、调用应用服务
        │
Application Services（server/src/service/*）：业务编排、事务边界、Job 创建、审计、host 路由校验
        │
    ┌───┴───────────────────────────┬───────────────────────────┬──────────────────┐
    ▼                               ▼                           ▼                  ▼
Repository trait（rspanel-storage）  AgentRegistry/AgentClient   Alerts / Plugin      EventBus
    │                               │
SQLite / PostgreSQL / MySQL   UnixSocketTransport（本地）
                              GatewayTransport（远程，M7）
```

- **Handler 薄、Service 厚**：Handler 只做类型/参数校验与响应映射；业务规则（权限组合、主机范围、状态检查、事务、审计、Job 编排）集中在应用服务。
- **权限校验前置且显式**：每个路由声明所需权限；Service 对资源归属/主机范围/目标状态/二次确认做补充检查。前端隐藏不作数。
- **事务边界在 Service**：跨表写入（创建 Job + 审计 + 更新状态）在同一事务完成；对外副作用（Agent 调用、通知发送）在事务提交后或由 Job 执行器触发。
- **事件总线**：Service 发布领域事件到进程内 `EventBus`（tokio broadcast）；SSE 网关按订阅主题、权限与 `host_id` 过滤后推送。关键状态（Job/告警/审计）以数据库为准。
- **配置**：`rspanel-server` 读取 `/etc/rspanel/server.toml`（root:rspanel 0640，含密码时 0600）；`rspanel-agent` 读取 `/etc/rspanel/agent.toml`（root:root 0600）。配置结构定义在 `rspanel-core::config`，未知字段拒绝（安全默认）；环境变量前缀 `RSPANEL_SERVER__` / `RSPANEL_AGENT__`。

## 5. 前端架构

- **技术栈**：React + TypeScript + Vite；React Router；TanStack Query（服务端状态）；Zustand（本地 UI 状态）；react-hook-form + zod；Tailwind CSS + 基于 Radix 的自有组件；ECharts、xterm.js、CodeMirror 6 懒加载；i18next（zh-CN/en）；Vitest + Testing Library + Playwright（后续）。
- **目录**：`web/src/app`、`web/src/features/<module>`、`web/src/components/ui`、`web/src/api`（`generated/` 由 OpenAPI 生成）、`web/src/stores`、`web/src/lib`、`web/src/locales`。
- **主机上下文**：顶部栏主机选择器（v0.1 仅 `local`；多机列出可见主机与在线状态）；路由/查询携带当前 `host_id`（主机级路径 `/hosts/{host_id}/...`，资源创建请求带 `host_id`，列表传 `?host_id=`）；切换主机刷新主机作用域查询。
- **契约**：`docs/api/openapi.json` 由 `rspanel-ctl export-openapi` 从 `rspanel-proto` 导出；`web/scripts/generate-api.mjs` 生成 TypeScript 类型/客户端（禁止手改）；CI 检查漂移。
- **实时**：SSE `/api/v1/events?topics=...&host_id=...`（Cookie 认证、权限/主机过滤、`Last-Event-ID` 短时重放）；终端 WS `/api/v1/ws/terminal/{session_id}`（创建时绑定 `host_id`）；断线自动重连并以 REST 兜底。
- **错误与 i18n**：API 返回 RFC 9457 Problem Details + 稳定 `code` + `request_id`（主机相关错误带 `host_id`）；前端按 `code` 本地化（zh-CN/en），未知错误回退 `detail` 并展示 `request_id`。
- **安全**：会话在 HttpOnly Cookie，不在 localStorage 保存凭据；CSRF token 通过 `GET /api/v1/auth/csrf` 获取并在变更请求头携带；不使用 `dangerouslySetInnerHTML` 渲染用户/日志内容；插件 UI 使用 `/plugin-ui/...` 短期 ticket + sandbox iframe。

## 6. 数据与状态归属

| 数据 | 归属 | 存储位置 | 说明 |
|------|------|----------|------|
| 主机登记、主机组、注册 token、证书指纹/状态 | server | 元数据库 | `hosts`/`host_groups`/`host_enrollment_tokens`；v0.1 仅 `local` |
| 用户、角色/主机范围绑定、会话、API Token | server | 元数据库 | 密码 Argon2id；Token 仅存哈希 |
| 系统设置、告警规则/通道/事件、审计 | server | 元数据库 | 通道凭据加密；审计含 `host_id` 与脱敏详情 |
| Job 与任务日志 | server | 元数据库 + 日志表（保留策略） | Job 含 `host_id`/`operation_id`/`fencing_token` |
| 站点/证书/数据库/应用栈登记 | server | 元数据库 | 按 `host_id` 作用域与复合唯一；只存逻辑 ID/期望配置/观察摘要，不存受管宿主绝对路径 |
| 加密凭据/私钥/CA | server | 元数据库密文 + 主密钥文件 + Gateway CA 文件 | 主密钥 `/var/lib/rspanel/server/master.key`（0600 `rspanel`）；CA 私钥 `/etc/rspanel/gateway/ca.key`（0600 root，最小权限访问） |
| 主机指标 | server | 内存环形缓冲 + `metric_rollups`（按 `host_id`） | 只存有语义的 gauge/rate 聚合；保留策略见 data-model |
| 插件包、manifest、权限/主机范围、KV | server | 文件（`[plugin] root`，默认 `/var/lib/rspanel/plugins`）+ 元数据库 | 插件不进入 Agent 进程；WASM Component 在非特权 server 内受 fuel/epoch/内存限制运行，最小默认拒绝 WASI + 受控 host imports |
| 宿主配置（Nginx、sshd、防火墙规则等） | 宿主 | 宿主标准路径（受管片段/规则） | Agent 负责读/写/校验/回滚/漂移检测 |
| 容器/Compose 状态 | 宿主 | Docker daemon | Agent 通过 Docker API/CLI 操作 |
| Agent 操作日志/待确认事务/输出缓冲 | agent | `/var/lib/rspanel/agent/{operations,pending}`（root 0600）+ 内存 | 仅最小恢复状态；重启后对账/回滚 |
| 面板运行日志 | 宿主磁盘 | `/var/log/rspanel/{server,agent,ctl}/`（固定路径 + `archive/*.log.gz`） | 结构化 JSON 行；进程内轮转/压缩归档，默认 30 天/总量上限；详见 [modules/logging.md](modules/logging.md)（N1 实现，当前尚未落盘） |
| 服务/站点/容器原始日志 | 宿主 | journald；`/var/log/nginx/rspanel-<site>-*.log`；Docker `/var/lib/docker/containers/*/*-json.log` | 由 Agent 按固定白名单路径查询；不复制进元数据库、不写入 SQL |
| 少量 SQL 日志 | server | 元数据库 `audit_logs`/`job_logs`（脱敏、限量、按天清理） | 仅操作审计、Job 摘要/截断日志、告警事件；原始日志不入 SQL |

**单一事实源原则**：server 保存业务登记与期望状态；Agent 每次关键变更前后采集实际状态（`observed`）并回传；状态不一致时界面显示“需修复/不同步”，不静默覆盖。

## 7. 核心数据流

### 7.1 浏览器请求生命周期

```mermaid
sequenceDiagram
    autonumber
    participant B as 浏览器
    participant S as RsPanel-server
    participant DB as 元数据库
    participant A as 目标主机 Agent（UDS 或 Gateway）
    B->>S: HTTPS /api/v1/...（Cookie + CSRF / Bearer；携带 host_id）
    S->>S: request_id → 认证 → CSRF → RBAC（权限 + 主机范围）→ 参数/主机上下文校验
    alt 只读且数据在元数据库
        S->>DB: 查询（按 host_id 过滤）
        DB-->>S: 行/聚合
    else 需要宿主数据/操作
        S->>A: RPC（meta 含 request_id / actor / job_id / host_id）
        A->>A: 校验对端身份/证书 SAN/请求 host_id + 参数校验 + 能力执行
        A-->>S: 结果 或 结构化错误
    end
    S->>DB: 写审计（高风险/写操作，含 host_id）
    S-->>B: JSON / Problem Details / 202 + Job
```

### 7.2 长任务（Job）数据流

```mermaid
sequenceDiagram
    autonumber
    participant B as 浏览器
    participant S as RsPanel-server
    participant DB as 元数据库
    participant A as 目标主机 Agent
    B->>S: POST /api/v1/...（含 host_id）
    S->>S: 鉴权/主机范围 + 参数校验 + 幂等检查
    S->>DB: 事务：写 Job(queued, host_id, operation_id, fencing_token) + 审计
    S-->>B: 202 Accepted + Job 对象
    S->>S: 按主机/kind 队列调度
    S->>DB: Job running
    S->>A: 执行调用（携带 operation_id + fencing_token）
    A-->>S: progress / logs / result（流式）
    S->>DB: 批量更新进度/日志 + 广播 SSE（带 host_id）
    S-->>B: SSE /api/v1/events（job 主题）
    alt 断连/超时
        S->>DB: Job → reconciling
        S->>A: 重连后 operations.status/list 对账
    end
    S->>DB: 终态 succeeded/failed/cancelled + 审计
```

### 7.3 Agent 能力调用

- **传输**：本地经 `/run/rspanel/agent.sock` 的 HTTP/1.1（JSON-RPC `POST /rpc/v1`、SSE `/events/v1`、WS `/ws/v1/terminal/{id}`、文件流 `/files/v1/content`）；多机远程经 Gateway 多路复用帧承载相同 JSON-RPC/事件/流语义（[multi-host.md](multi-host.md) §4）。
- **路由**：`AgentRegistry` 按 `host_id` 选择 `UnixSocketTransport`/`GatewayTransport`，并缓存每个主机的协议版本、方法与宿主能力；目标主机离线返回 `host_offline`（Problem Details 带 `host_id`），不影响其他主机。
- **调用上下文**：参数/信封携带 `request_id`、`host_id`、`actor`（用户 ID/用户名/角色摘要或 `plugin:<id>`、`token:<id>`）与 `job_id`/`operation_id`/`fencing_token`（如适用）；Agent 校验 `host_id` 与自身身份一致（远程校验证书 SAN），并在本地日志中记录，不保存用户业务数据。
- **能力注册**：命名空间 `host.*`、`files.*`、`terminal.*`、`pkg.*`、`sites.*`、`databases.*`、`containers.*`、`security.*`、`operations.*`、`logs.*`（N1）；每次调用前做方法白名单、参数 schema 校验与路径/目标约束；未知方法返回 JSON-RPC `-32601`。`rspanel-proto` 的 `CapabilityCatalog` 维护方法 → 最低协议/Agent 版本/宿主能力映射。

### 7.4 实时事件流

- **Agent → Server**：本地 UDS SSE `/events/v1`；远程为 Gateway `EVENT_SUBSCRIBE/EVENT` 帧（同一事件信封）。
- **Server → 浏览器**：`GET /api/v1/events?topics=...&host_id=...`（SSE）：统一信封 `{topic,type,ts,payload}`，宿主相关 `payload` 含 `host_id`；主题：`job`、`host`（type `host.metrics`、`host.agent_status`）、`alerts`、`resources`、`plugins`、`system`；按主题权限 + 主机范围过滤；有界队列、心跳、`Last-Event-ID` 短时重放；终端走独立 WebSocket。
- 事件不承担可靠消息队列职责：关键状态以数据库为准；SSE 只做低延迟通知，断线后客户端以 REST 查询恢复。

## 8. 横切关注点

- **安全**：见 [security-model.md](security-model.md) 与 [multi-host.md](multi-host.md) §6。边界：浏览器↔server（认证/CSRF/CORS 默认同源）、server↔本地 Agent（UDS 权限 + SO_PEERCRED）、server↔远程 Agent（出站 mTLS + 证书 SAN/吊销 + Gateway 校验）、server↔插件（WASM 沙箱 + 显式权限/主机范围）、Agent↔宿主（参数化调用、路径安全、配置校验与回滚）。
- **审计**：所有写操作、敏感读取（凭据揭示、终端会话、敏感下载、主机注册/审批/退役/升级）由 server 写审计（带 `host_id`、`request_id`、`job_id`），敏感字段脱敏。
- **可观测性**：结构化日志（`tracing`），字段含 `request_id`、`host_id`、`method`、`path`、`status`、`latency_ms`、`error_code`；`/healthz`（进程存活）与 `/readyz`（仅控制面就绪）分离；主机健康由 `/api/v1/hosts` 摘要与 `/api/v1/hosts/{id}/health` 提供。
- **错误模型**：浏览器统一 RFC 9457 Problem Details（可含 `host_id`）；内部 `thiserror` 分类错误映射到稳定 `code`/HTTP 状态；不泄露内部路径/SQL/密钥。
- **国际化**：稳定错误码 + 前端 zh-CN/en 映射；用户可见邮件/Webhook 模板支持语言字段。

## 9. 模块地图

| 模块 | 归属进程 | Crate / 前端目录 | 文档 |
|------|----------|------------------|------|
| 核心契约 | 共享 | `rspanel-core`、`rspanel-proto` | [core-contracts.md](modules/core-contracts.md) |
| Web API / 应用服务 | server | `rspanel-server`、`web/` | [server-api.md](modules/server-api.md) |
| Agent（本地/远程身份与操作围栏） | agent | `rspanel-agent`、`rspanel-agent-client`、`rspanel-gateway` | [privileged-agent.md](modules/privileged-agent.md) |
| 多机扩展设计 | server + agent | 上述 + `rspanel-gateway` | [multi-host.md](multi-host.md) / [ADR-0013](adr/0013-multi-host-agent-gateway.md) |
| 主机概览与监控 | agent + server | `rspanel-host` | [host-monitoring.md](modules/host-monitoring.md) |
| 终端与文件 | agent | `rspanel-terminal`、`rspanel-fs` | [terminal-files.md](modules/terminal-files.md) |
| 网站与反向代理 | agent | `rspanel-sites`、`rspanel-pkg` | [sites-proxy.md](modules/sites-proxy.md) |
| 数据库管理 | agent | `rspanel-database`、`rspanel-pkg` | [databases.md](modules/databases.md) |
| 容器与应用商店 | agent | `rspanel-container` | [containers-apps.md](modules/containers-apps.md) |
| 防火墙与安全 | agent | `rspanel-security`、`rspanel-pkg` | [security-firewall.md](modules/security-firewall.md) |
| 用户 / RBAC / 会话 | server | `rspanel-server`、`rspanel-storage` | [users-rbac.md](modules/users-rbac.md) |
| 审计与告警 | server | `rspanel-storage`、`rspanel-alerts` | [audit-alerts.md](modules/audit-alerts.md) |
| 插件系统 | server | `rspanel-plugin` | [plugin-system.md](modules/plugin-system.md) |
| 前端 | 浏览器 | `web/` | [frontend.md](modules/frontend.md) |
| 计划任务与备份（v0.2） | server + agent | `rspanel-scheduler`（预留） | [scheduler-backup.md](modules/scheduler-backup.md) |

## 10. 演进约束

1. **不提前分布式化**：v0.1 单 server 单（本地）agent；多机按 [multi-host.md](multi-host.md) 阶段 M7/M8 演进；所有宿主路径与操作必须在 Agent 侧，server 不出现宿主绝对路径逻辑。
2. **主机上下文从第一天存在**：新增任何宿主作用域表/API/RPC/事件/Job/审计/告警都必须带 `host_id` 并在权限与测试中验证；禁止重新引入全局唯一约束或单一 Agent 单例假设。
3. **协议版本化**：浏览器 API `/api/v1`、Agent 协议 `v1`（含 semver 与方法级能力）、Gateway 帧 `ver=1`、插件 ABI `1`；破坏性改动走新版本与 ADR。
4. **凭据不落地明文**：server 内存中仅在需要时解密，DTO 只返回 `has_*`/掩码；日志与审计默认脱敏；CA/主密钥最小权限保护。
5. **可回滚的系统变更**：宿主配置变更统一 “校验 → 备份 → 应用 → 验证 → 失败回滚”；SSH 等待确认事务持久化，Agent 崩溃/重启后仍可恢复回滚。
6. **插件不进入 Agent**：插件始终运行在非特权 server 进程的 WASM 沙箱中；宿主能力经 server 主机范围授权 + 代理 + 审计。
7. **文档与契约同步**：新增/调整协议、表结构、权限字符串、错误码、能力 ID 或用户可见行为时，同步文档与 ADR；契约测试校验导出物与代码一致。
