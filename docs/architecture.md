# rspanel 架构说明

本文描述 rspanel 的系统分层、进程与权限拓扑、Cargo workspace 边界、前后端结构、数据归属与核心数据流。关键决策的理由见 [adr/README.md](adr/README.md)，具体接口与流程见 [protocols.md](protocols.md)、[detailed-design.md](detailed-design.md) 与 [modules/README.md](modules/README.md)。

> 当前为文档基线，代码尚未实现；本文定义的边界是 M1 起实现与评审的基线。

## 1. 架构目标与约束

- **单机优先**：首期只接入本机 Agent（Unix Domain Socket），但 Agent 协议、客户端传输层与领域模型预留远程节点扩展点，不引入分布式协调复杂度。
- **非特权控制面 + 特权执行面**：`rspanel-server` 以系统用户 `rspanel` 运行；`rspanel-agent` 以 root 运行；Agent 不监听 TCP，仅暴露受保护的本地 Unix Socket。
- **可替换存储**：默认 SQLite（WAL），仓储 trait 与按方言拆分的迁移支持 PostgreSQL / MySQL。
- **前后端契约化**：浏览器 API 使用 REST + OpenAPI；实时事件走 SSE；终端走 WebSocket；前端类型由 OpenAPI 生成，不手写重复契约。
- **安全与审计内建**：鉴权、RBAC、CSRF、审计在 server 侧；Agent 侧做能力白名单与参数校验；敏感数据加密与脱敏是全链路约束。
- **文档驱动**：模块边界、协议、数据模型、权限常量与安全默认值先写入文档/ADR，再进入实现与测试。

## 2. 系统总览

```mermaid
flowchart TB
    subgraph Client["浏览器 / 自动化客户端"]
        UI["React SPA<br/>REST + SSE + WebSocket"]
        CLI["CI / 脚本<br/>API Token"]
    end

    subgraph Host["Linux 主机（systemd）"]
        RP["反向代理（可选）<br/>Caddy / Nginx + HTTPS"]
        subgraph ServerProc["rspanel-server（用户 rspanel，非特权）"]
            API["axum HTTP API / OpenAPI<br/>/api/v1"]
            STATIC["内嵌 SPA 静态资源"]
            AUTH["认证 / RBAC / CSRF<br/>会话与 API Token"]
            JOBS["Job 队列与事件总线"]
            PLUG["WASM 插件宿主<br/>wasmtime + host ABI"]
            ALERT["告警评估与通知"]
            STORE["仓储层<br/>rspanel-storage"]
        end
        DB[("元数据库<br/>SQLite 默认 / PostgreSQL / MySQL")]
        subgraph AgentProc["rspanel-agent（root，仅 UDS）"]
            RPC["UDS HTTP RPC / SSE / WS<br/>能力注册与参数校验"]
            HOSTM["host：监控 / 进程 / systemd"]
            FSM["fs：安全文件操作 / 归档"]
            TERM["terminal：PTY 会话"]
            PKGM["pkg：apt / dnf / pacman"]
            SITE["sites：Nginx/OpenResty / ACME"]
            DBM["database：MySQL/PostgreSQL/Redis"]
            CONT["container：Docker / Compose"]
            SEC["security：UFW/firewalld / SSH / fail2ban"]
        end
        SYS["宿主系统<br/>systemd / 包管理器 / 服务 / 配置 / 容器"]
    end

    UI -->|HTTPS| RP --> API
    CLI -->|HTTPS| RP
    API --- STATIC
    API --> AUTH --> JOBS
    API --> STORE
    JOBS --> STORE
    API --> ALERT --> STORE
    API --> PLUG
    STORE --> DB
    API <-->|Unix Socket<br/>/run/rspanel/agent.sock| RPC
    RPC --> HOSTM & FSM & TERM & PKGM & SITE & DBM & CONT & SEC
    HOSTM & FSM & TERM & PKGM & SITE & DBM & CONT & SEC --> SYS
```

### 2.1 进程与权限模型

| 进程 | 运行身份 | 监听 | 职责 | 明确禁止 |
|------|----------|------|------|----------|
| `rspanel-server` | 系统用户 `rspanel:rspanel`（无登录） | `127.0.0.1:7080`（可配置） | 静态 SPA、REST API、SSE/WS 入口、认证/RBAC、业务编排、Job 状态、元数据库、审计、告警、插件宿主 | 以 root 运行、直接执行特权系统命令、直接读取任意宿主文件、直接操作 systemd/包管理器 |
| `rspanel-agent` | `root` | 仅 Unix Socket `/run/rspanel/agent.sock`（目录 `/run/rspanel` 0750 `root:rspanel`，socket 0660） | 能力注册、参数校验、执行受控系统操作、采集指标、PTY、文件流、配置应用与回滚 | 监听网络端口、访问业务数据库、保存用户密码/业务审计主数据、执行任意未声明 shell 命令 |
| `rspanel-ctl` | 管理员（sudo/root）或只读查询用户 | 无 | 生成一次性 setup token、重置管理员密码、导出诊断、校验配置、维护 | 绕过 server 的业务鉴权直接修改业务数据（除明确的应急恢复子命令） |

**启动顺序**：`rspanel-agent` 先启动并创建 UDS；`rspanel-server` 启动后检查自身元数据库与 Agent 连通性，加载能力清单。Agent 短暂不可用时 server 仍可启动并服务只读/认证页面，依赖 Agent 的请求返回 `503` 与结构化错误。

**未来多节点预留**：`rspanel-agent-client` 定义 `AgentTransport` 抽象（当前实现 `UnixSocketTransport`）。未来可增加 `MtlsTcpTransport` 并在 server 元数据中启用 `hosts` 多行；Agent 协议中的 `host_id`、版本协商与能力发现已为此预留，但 v0.1 只登记一个 `local` 主机。

## 3. Cargo Workspace 与边界

```text
crates/
├── rspanel-core            # 纯领域类型、错误、配置结构、ID/时间、权限常量；无 I/O
├── rspanel-proto           # 浏览器 API DTO、Agent RPC 模型、事件、插件 manifest、utoipa schema
├── rspanel-storage         # 仓储 trait + SQLite/PostgreSQL/MySQL 实现 + 迁移 + 密钥信封存储
├── rspanel-agent-client    # Server 侧 Agent 客户端：UDS RPC、SSE 订阅、终端/文件流、超时/重试
├── rspanel-host            # 主机信息、指标采集、进程与 systemd 服务管理
├── rspanel-fs              # 能力受限文件操作、路径校验、归档、流式传输
├── rspanel-terminal        # PTY 会话管理、输出缓冲、窗口调整、会话生命周期
├── rspanel-pkg             # 包管理适配：apt/dnf/pacman（安装、查询、校验）
├── rspanel-sites           # Nginx/OpenResty 配置模型、渲染、校验、reload、回滚、ACME
├── rspanel-database        # MySQL/PostgreSQL/Redis 生命周期、账号/权限、连通性检查
├── rspanel-container       # Docker/Compose 适配、应用模板渲染与生命周期编排
├── rspanel-security        # 防火墙后端、SSH 加固、fail2ban、安全基线检查
├── rspanel-alerts          # 告警规则评估、通知通道（SMTP/Webhook）与投递
├── rspanel-plugin          # WASM Component 插件宿主、manifest、权限、KV、UI 资源服务
├── rspanel-scheduler       # 计划任务与备份（v0.2，预留 crate 接口）
├── rspanel-agent           # root 守护进程：组合 host/fs/terminal/pkg/sites/database/container/security
├── rspanel-server          # 非特权服务：HTTP/WS/SSE、业务服务、存储、告警、插件宿主
└── rspanel-ctl             # 管理 CLI（setup-token、reset-admin、doctor、export-openapi 等）
web/                        # React + TypeScript 前端（独立 package，pnpm）
packaging/                  # deb/rpm/pacman、systemd units、sysusers/tmpfiles、脚本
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
    AGENT --> FEAT
    AGENT --> PROTO
    AGENT --> CORE
    SERVER --> CORE
    SERVER --> PROTO
    SERVER --> STOR
    SERVER --> ACLIENT
    SERVER --> ALERTS
    SERVER --> PLUGIN
    SERVER --> SCHED
    CLI --> CORE
    CLI --> PROTO
```

规则：

1. **`rspanel-server` 不依赖任何特权领域 crate**（`host/fs/terminal/pkg/sites/database/container/security`）；只能通过 `rspanel-agent-client` 调用 Agent。编译依赖图是权限边界的静态保障。
2. **领域 crate 不被编译进 server**；它们由 `rspanel-agent` 组合并通过 `rspanel-proto` 定义 RPC 参数/结果类型。
3. **`rspanel-core` 无 I/O 与运行时依赖**：只包含领域枚举、错误码、权限/角色定义、ID/时间工具、配置结构（serde）等，可被所有 crate 复用。
4. **`rspanel-proto` 是唯一线协议定义地**：浏览器 DTO、Agent RPC、事件、插件 manifest 与 `utoipa` schema 都在这里；禁止在 handler/agent 模块中私自定义同名结构。
5. 前端不直接依赖 Rust 代码；TypeScript 类型由导出的 OpenAPI 生成。

## 4. 后端分层

```text
HTTP / WS / SSE 入口（axum router）
        │
中间件链：request_id → 日志 → 安全响应头 → 限流 → 认证 → CSRF → RBAC
        │
Handler（rspanel-server/src/api/handler/*）：参数提取、DTO 校验、调用应用服务
        │
Application Services（server/src/service/*）：业务编排、事务边界、Job 创建、审计
        │
    ┌───┴─────────────────────────┬──────────────────────────┐
    ▼                             ▼                          ▼
Repository trait（rspanel-storage）  AgentClient（RPC/流）      Alerts / Plugin / EventBus
    │                             │
SQLite / PostgreSQL / MySQL    rspanel-agent（UDS）
```

- **Handler 薄、Service 厚**：Handler 只做类型/参数校验与响应映射；业务规则（权限组合、状态检查、事务、审计、Job 编排）集中在应用服务。
- **权限校验前置且显式**：每个路由声明所需权限；Service 对“资源归属/目标状态/二次确认”做补充检查。前端隐藏不作数。
- **事务边界在 Service**：跨表写入（如创建 Job + 审计 + 更新状态）在同一事务内完成；对外副作用（Agent 调用、通知发送）在事务提交后或由 Job 执行器触发，避免长事务。
- **事件总线**：Service 发布领域事件到进程内 `EventBus`（tokio broadcast + 持久化需要的事件如审计/Job 状态写库）；SSE 网关按订阅主题与权限过滤后推送。
- **配置**：`rspanel-server` 读取 `/etc/rspanel/server.toml`（环境变量覆盖）；`rspanel-agent` 读取 `/etc/rspanel/agent.toml`。配置结构定义在 `rspanel-core::config`，未知字段拒绝或告警（安全默认）。

## 5. 前端架构

- **技术栈**：React + TypeScript + Vite；路由使用 React Router；服务端状态使用 TanStack Query；本地 UI 状态使用 Zustand；表单使用 react-hook-form + zod；样式使用 Tailwind CSS + 基于 Radix 的自有组件（设计令牌见 [ui-guidelines.md](ui-guidelines.md)）。
- **目录**：`web/src/app`（入口、路由、布局、主题、i18n）、`web/src/features/<module>`（按模块组织页面/组件/hooks）、`web/src/components/ui`（通用组件）、`web/src/api`（生成的 OpenAPI 类型/客户端与 fetch 封装）、`web/src/stores`、`web/src/lib`。
- **契约**：`docs/api/openapi.json` 由 `rspanel-ctl export-openapi`（或专用 bin）从 `rspanel-proto` 导出；前端经脚本生成 TypeScript 类型；生成物禁止手改。CI 检查导出物与提交一致。
- **实时**：SSE 连接 `/api/v1/events`（携带 Cookie，事件按权限过滤；支持 `Last-Event-ID` 短时重放）；终端使用 WebSocket `/api/v1/ws/terminal/{session_id}`。断线自动重连并回补查询（TanStack Query invalidate）。
- **错误与 i18n**：API 返回 RFC 9457 Problem Details + 稳定 `code`；前端按 `code` 映射本地化文案（zh-CN/en），未知错误回退到服务端 `detail` 并展示 `request_id`。
- **安全**：不在 localStorage 保存会话 token（会话在 HttpOnly Cookie）；CSRF token 从 `GET /api/v1/auth/csrf` 获取并在变更请求头携带；严格避免 `dangerouslySetInnerHTML`，日志/终端输出按纯文本渲染；上传与下载走受控 API。

## 6. 数据与状态归属

| 数据 | 归属 | 存储位置 | 说明 |
|------|------|----------|------|
| 用户、角色、会话、API Token | server | 元数据库 | 密码 Argon2id；Token 仅存哈希 |
| 系统设置、告警规则/通道/事件 | server | 元数据库 | 通道凭据加密 |
| 审计日志 | server | 元数据库 | 追加写；敏感字段脱敏 |
| Job 与任务日志 | server | 元数据库 + 日志表（保留策略） | Agent 执行过程事件回传后记录 |
| 站点/数据库/应用实例登记 | server | 元数据库 | 期望状态与观测摘要；实际配置在宿主 |
| 加密凭据/私钥 | server | 元数据库密文 + 主密钥文件 | 信封加密；主密钥 `/var/lib/rspanel/server/master.key`（0600 `rspanel`） |
| 主机指标原始/降采样 | server | 元数据库（内存环形缓冲 + 保留策略） | Agent 采样并推送/推拉 |
| 插件包、manifest、权限授权、KV | server | 文件（`/var/lib/rspanel/server/plugins`）+ 元数据库 | 插件代码不进入 Agent 进程 |
| 宿主配置（Nginx、sshd、防火墙规则等） | 宿主 | 宿主标准路径（按受管片段/规则） | Agent 负责读/写/校验/回滚 |
| 容器/Compose 状态 | 宿主 | Docker daemon | Agent 通过 Docker API/CLI 操作 |
| 原始监控环形缓冲 | agent | Agent 内存（可选） | 重启丢失可接受；持久历史归 server |
| Agent 日志 / server 日志 | 宿主管道 | journald（stderr） | 结构化 JSON/文本；不落敏感值 |

**单一事实源原则**：server 保存业务登记与期望状态；Agent 每次关键变更前后采集实际状态（`observed`）并回传；状态不一致时界面显示“需修复/不同步”，不静默覆盖。

## 7. 核心数据流

### 7.1 浏览器请求生命周期

```mermaid
sequenceDiagram
    autonumber
    participant B as 浏览器
    participant S as rspanel-server
    participant DB as 元数据库
    participant A as rspanel-agent
    B->>S: HTTPS /api/v1/...（Cookie + CSRF / Bearer）
    S->>S: request_id → 认证 → CSRF → RBAC → 参数/权限校验
    alt 只读且数据在元数据库
        S->>DB: 查询（仓储）
        DB-->>S: 行/聚合
    else 需要宿主数据/操作
        S->>A: UDS JSON-RPC（含 request_id / actor 审计上下文）
        A->>A: SO_PEERCRED 校验 + 参数校验 + 能力执行
        A-->>S: 结果 或 结构化错误
    end
    S->>DB: 写审计（高风险/写操作，同事务或提交后 best-effort）
    S-->>B: JSON / Problem Details / 202 + Job
```

### 7.2 长任务（Job）数据流

```mermaid
sequenceDiagram
    autonumber
    participant B as 浏览器
    participant S as rspanel-server
    participant DB as 元数据库
    participant A as rspanel-agent
    B->>S: POST /api/v1/...（如创建站点/安装应用）
    S->>S: 鉴权 + 参数校验 + 幂等检查
    S->>DB: 事务：写 Job(queued) + 审计
    S-->>B: 202 Accepted + Job 对象
    S->>S: 队列调度（并发/能力限额）
    S->>DB: Job running
    S->>A: RPC 执行（stream/事件携带 job_id）
    A-->>S: progress / logs / result 事件
    S->>DB: 更新进度/日志（有界批量）并广播 SSE
    S-->>B: SSE /api/v1/events（job 主题）
    S->>DB: 终态 succeeded/failed/cancelled + 审计
```

### 7.3 Agent 能力调用

- Server 通过 `rspanel-agent-client` 连接 `/run/rspanel/agent.sock`，使用 HTTP/1.1 over UDS 的 JSON-RPC 2.0（`POST /rpc/v1`）执行一元调用；事件订阅通过 SSE（`GET /events/v1`）；终端通过 WebSocket（`/ws/v1/terminal/{id}`）；文件内容通过流式 HTTP（`/files/v1/...`）。
- 每次调用携带 `request_id`、`actor`（用户 ID/用户名/角色摘要或 `plugin:<id>`、`token:<id>`）和 `job_id`（如适用）；Agent 将其写入 journal 日志并在错误中回显 request_id，不保存用户业务数据。
- Agent 端能力按命名空间注册（`host.*`、`fs.*`、`terminal.*`、`pkg.*`、`sites.*`、`database.*`、`container.*`、`security.*`），每次调用前做方法白名单、参数 schema 校验与路径/目标白名单校验；未知方法返回 JSON-RPC `-32601`。

### 7.4 实时事件流

- Agent → Server：Server 维持到 Agent 的事件订阅（SSE 长连接，自动重连）；接收主机指标、Job 步骤日志、服务状态变化等，转换为内部领域事件。
- Server → 浏览器：`GET /api/v1/events`（SSE）按主题与用户权限过滤；事件格式 `event: <topic>` + JSON `data`（含 `event_id`、`ts`、`type`、`payload`）。终端为 WS 双向；不经过 SSE。
- 事件不承担可靠消息队列职责：关键状态（Job 终态、告警事件）以数据库为准；SSE 仅做低延迟通知，客户端断线后通过 REST 查询恢复。

## 8. 横切关注点

- **安全**：见 [security-model.md](security-model.md)。重点边界：浏览器↔server（认证/CSRF/CORS 默认同源）、server↔agent（UDS 权限 + SO_PEERCRED + 能力校验）、server↔插件（WASM 沙箱 + 显式权限）、agent↔宿主（参数化调用、配置校验与回滚）。
- **审计**：所有写操作、敏感读取（查看凭据/私钥、终端会话开始/结束、下载敏感文件）由 server 写审计；Job 关联 `request_id` 与 `job_id`；插件调用通过 server 代理并标注插件身份。
- **可观测性**：结构化日志（`tracing`），字段包含 `request_id`、`method`、`path`、`status`、`latency_ms`、`error_code`；`/healthz`（进程存活）与 `/readyz`（数据库与 Agent 连通性）分离；Agent 自身暴露状态经 `agent.health` RPC。
- **错误模型**：对外统一 Problem Details（`type`/`title`/`status`/`detail`/`code`/`request_id`/`errors`）；内部使用 `thiserror` 分类，禁止将内部错误/路径/密钥写入对外 `detail`。
- **国际化**：后端错误码稳定、消息以英文/中文资源映射由前端本地化；用户可见邮件/Webhook 模板支持语言字段。

## 9. 模块地图

| 模块 | 归属进程 | Crate / 前端目录 | 文档 |
|------|----------|------------------|------|
| 核心契约 | 共享 | `rspanel-core`、`rspanel-proto` | [core-contracts.md](modules/core-contracts.md) |
| Web API / 应用服务 | server | `rspanel-server`、`web/` | [server-api.md](modules/server-api.md) |
| 特权 Agent | agent | `rspanel-agent`、`rspanel-agent-client` | [privileged-agent.md](modules/privileged-agent.md) |
| 主机概览与监控 | agent（采集） + server（存储/展示） | `rspanel-host` | [host-monitoring.md](modules/host-monitoring.md) |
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

1. **不提前分布式化**：v0.1 单 server 单 agent；多节点通过 `AgentTransport` 扩展，不在业务层写死本机路径（所有宿主操作必须在 Agent 侧，server 侧不出现 `/etc/nginx` 等宿主路径）。
2. **协议版本化**：浏览器 API `/api/v1`、Agent RPC `v1`、插件 ABI `1` 均携带/声明版本；破坏性改动走新版本与 ADR。
3. **凭据不落地明文**：server 内存中仅在需要时解密，DTO 只返回 `has_*`/掩码；日志与审计默认脱敏。
4. **可回滚的系统变更**：影响宿主服务的配置变更统一采用 “校验 → 备份 → 应用 → 验证 → 失败回滚” 模式（见详细设计）。
5. **插件不进入 Agent**：插件始终运行在非特权 server 进程的 WASM 沙箱中；需要宿主能力时通过 server 的能力代理调用 Agent，受 RBAC/授权与审计约束。
6. **文档与契约同步**：新增/调整协议、表结构、权限字符串、错误码或用户可见行为时，同步对应文档与 ADR；契约测试校验导出物与代码一致。
