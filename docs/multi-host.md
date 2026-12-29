# 多机扩展设计（Multi-Host Extension）

本文定义 RsPanel 从单机（本地 Agent + UDS）扩展到**单控制面 + 多主机 Agent** 的架构、协议、身份、数据模型、权限、任务、监控告警、插件与部署方案。v0.1 实现只启用本地 `local` 主机与 UDS 传输；远程多机按本文分阶段实现（路线见 [roadmap.md](roadmap.md)）。关键决策见 [ADR-0013](adr/0013-multi-host-agent-gateway.md)。

## 1. 目标与范围

### 1.1 目标

1. 一个 RsPanel 控制面（server）管理多台 Linux 主机（local + 远程 Agent），支持按主机选择/分组查看与操作。
2. 远程 Agent 保持最小攻击面：**不监听任何入站 TCP 端口**，仅主动向控制面 Gateway 建立 mTLS 出站长连接；本地 Agent 继续使用 UDS。
3. 所有业务对象、API、Job、审计、告警、事件与插件能力具备明确且一致的 `host_id` 主机上下文。
4. 支持主机身份可信注册、证书轮换/吊销、离线检测、版本协商与滚动升级，不以共享静态口令作为远程认证手段。
5. 单控制面是信任根这一事实被明确接受并在安全模型/权限模型（主机范围）中缓解；不引入多 Server 高可用。

### 1.2 阶段划分

| 阶段 | 范围 | 对应路线 |
|------|------|----------|
| 单机基线 | 本地 `local` 主机 + UDS；文档/数据模型/API/协议预留主机维度与远程接口 | v0.1（当前） |
| 多机基础（M7） | Agent Gateway（mTLS 出站长连接/多路复用）、主机注册/证书生命周期/吊销、主机上下文 API 与数据迁移、主机会话与文件/终端、远程 Job + 操作围栏对账、滚动升级、主机选择 UI | v0.2 |
| 多机运营（M8） | 主机组/批量操作、主机范围 RBAC/Token/插件授权、多机监控聚合、告警主机选择器、审计导出/主机过滤、运维体验与性能硬化 | v0.3 |
| 远期 | 多控制面 HA、跨机房/离线代理、主机级 Agent 策略（break-glass）；需新 ADR，不在当前范围 | v1.0+ 评估 |

### 1.3 非目标（当前设计不承诺）

- 多控制面高可用/多写（v0.1 及多机基础阶段仍为单 server 实例，单实例锁见 [data-model.md](data-model.md) §6）。
- 无需 Agent 的 SSH-only 纳管（可作为未来独立传输实现 `AgentTransport`，不纳入本设计）。
- 跨主机资源迁移/调度编排（Kubernetes 式工作负载调度）；RsPanel 是运维面板，不是集群编排器。
- 主机间对等通信（所有控制流经 server 中转）。

## 2. 拓扑与组件

```mermaid
flowchart TB
    U["管理员浏览器 / API 客户端"] -->|HTTPS / SSE / WS| S
    subgraph Control["控制面主机（单 server 实例）"]
        S["rspanel-server<br/>HTTP API / RBAC(host scope) / JobScheduler / AgentRegistry / Plugins"]
        GW["Agent Gateway<br/>mTLS 7443 / enrollment / connection registry / stream mux"]
        LA["本地 rspanel-agent<br/>UDS /run/rspanel/agent.sock"]
        S -->|UnixSocketTransport| LA
        S --> GW
        GW -.->|出站 mTLS WSS（Agent 发起）| RA
    end
    subgraph H1["远程主机 A（可 NAT 后）"]
        RA["rspanel-agent（root）<br/>仅出站长连接，不监听入站端口"]
        HA["系统服务 / 文件 / Nginx / Docker / DB…"]
        RA --> HA
    end
    subgraph H2["远程主机 B"]
        RB["rspanel-agent（root）"]
    end
    GW -.-> RB
```

- **本地 Agent**：保持 v0.1 UDS HTTP/WS/SSE 与 `SO_PEERCRED` 认证，`host_id = local`（引导时创建的唯一保留 ID）。
- **Agent Gateway**：server 内的独立监听器/子系统（规划 crate `rspanel-gateway`，由 server 组合），端口默认 `7443`，仅接受 TLS 1.3 + mTLS。负责：Agent 出站长连接接入、证书/主机身份校验、连接注册表（`host_id -> connection`）、逻辑流多路复用、心跳与限流、注册/续期接口。
- **AgentRegistry（server 侧）**：统一抽象 `AgentTransport`：`UnixSocketTransport`（本地）与 `GatewayTransport`（远程）；按 `host_id` 提供 RPC、事件订阅、流式会话与能力缓存；业务层不再持有单一 `AgentClient` 单例。
- **通信方向**：所有远程控制请求由 server 经既有出站连接发给 Agent（多路复用流），因此 Agent 无需开放入站端口，适合 NAT/云安全组场景；Agent 必须能访问 Gateway 的 `wss://<gateway-host>:7443/agent/v1/connect`。
- **Server 的内嵌 Gateway**：默认仅当 `[agent_gateway].enabled = true` 时监听；可配置独立监听地址/证书；不通过普通反向代理暴露（见 [deployment.md](deployment.md)）。

## 3. 主机身份、注册与生命周期

### 3.1 身份模型

- **`host_id`**：控制面生成的不可变 UUID v7（本地主机保留固定字符串 `local`）；写入 `hosts`、Agent 证书 URI SAN `urn:rspanel:host:<host_id>` 与 Agent 配置；Server 始终以证书/连接身份为准，不信任 Agent 自称的 host_id。
- **`machine_id`**：`/etc/machine-id` 仅作为属性记录（用于克隆/重装提示），不作为主键；克隆镜像出现重复 `machine_id` 时 UI 告警并阻止/提示管理员确认（不自动合并）。
- **Agent 密钥**：首次注册时 Agent 本地生成 Ed25519 密钥对（私钥 0600 root）；向控制面提交 CSR；控制面签发客户端证书（有效期 90 天，可配置，到期前自动轮换）；控制面保存证书指纹/序列号/到期时间用于状态展示与吊销。
- **控制面 CA**：内部 CA（Ed25519/ECDSA P-256），私钥文件 `/etc/rspanel/gateway/ca.key`（root:root 0600）或 `[secrets]` 管理；CA 证书分发给 Agent 用于校验 Gateway 服务端证书；服务端证书可用公共/内部 CA 签发，Agent 必须校验主机名（`gateway_url`）与信任链。CA 轮换支持交叉签名阶段（旧 CA 信任保留至所有 Agent 完成轮换）。
- **Gateway 服务端证书**：`/etc/rspanel/gateway/tls.crt|key`（可由管理员配置公共 ACME 证书或内部 CA 签发）；Agent 端 `ca_file` 校验。

### 3.2 主机状态机

```mermaid
stateDiagram-v2
    [*] --> pending: 注册（需审批时）
    [*] --> online: 注册并自动批准
    pending --> online: 管理员批准/自动批准
    pending --> rejected: 管理员拒绝/令牌过期清理
    online --> offline: 心跳超时（默认 30s）
    offline --> online: 重连 + 心跳
    online --> disabled: 管理员禁用（拒绝新连接，保留数据）
    offline --> disabled
    disabled --> offline: 重新启用（等待重连）
    online --> renewing: 证书轮换
    renewing --> online: 新证书生效
    online --> retired: 退役（吊销证书，资源只读/待处理）
    offline --> retired
    disabled --> retired
    rejected --> [*]
    retired --> [*]
```

- **心跳**：Agent 每 10 秒发送心跳（或复用长连接 ping）；`last_seen_at` 更新；离线阈值默认 30 秒（可配置）；状态变化写审计并广播 SSE `host` 主题。`agent_offline` 告警按主机维度评估，不使用全局连接状态。
- **注册流程**：

```mermaid
sequenceDiagram
    autonumber
    participant Admin as 管理员
    participant S as rspanel-server
    participant A as 新主机 rspanel-agent
    Admin->>S: POST /api/v1/hosts/enrollment-tokens（权限 hosts:manage）
    S-->>Admin: 一次性 enrollment token（明文仅返回一次，DB 存哈希，TTL 10 分钟）
    Admin->>A: 安装 Agent-only 包并执行 rspanel-agent enroll --gateway <url> --token <token>
    A->>A: 生成密钥对（0600 root）；保存 gateway_url/ca
    A->>S: HTTPS/WSS 连接到 Gateway 注册接口（校验服务端 TLS；提交 token + CSR + machine_id/os/arch）
    S->>S: 校验 token 未过期/未使用；创建 host 记录（host_id = UUIDv7；状态 pending 或 online）
    S-->>A: 签发主机证书（URI SAN = urn:rspanel:host:<host_id>）+ 返回 host_id/配置（或待审批状态）
    A->>S: mTLS WSS /agent/v1/connect（客户端证书）
    S->>S: 验证证书链/有效期/SAN/吊销状态；绑定连接 host_id；能力握手
    S-->>A: welcome（协议版本、心跳间隔、订阅策略）
    A-->>S: heartbeat + capabilities
```

- **审批策略**：配置 `[agent_gateway].auto_approve_enrollment`（默认 `false` 首次需要管理员在 UI 批准；小规模受信环境可显式开启）。注册 token 与创建者/预期标签绑定，一次性使用，TTL 10 分钟，失败/过期清理。
- **重装/替换**：同一物理机重装后应使用新的注册 token，生成新 `host_id`；管理员可通过“替换主机”流程将旧主机退役并把资源登记迁移/重新同步（不自动静默合并）；旧证书立即吊销。
- **退役/吊销**：`POST /api/v1/hosts/{id}/retire` 吊销证书并断开连接；历史审计/指标保留按策略；关联站点/数据库/Stack 等资源标记为 `host_retired` 只读或要求显式迁移/清理。吊销列表（证书序列号/指纹）由 Gateway 实时校验（连接时 + 轮换时）并定期清理过期项。
- **远程 Agent 配置**：`agent.toml` 增加 `[remote]`（`enabled/gateway_url/cert_file/key_file/ca_file`）与 `[host].host_id`（由注册流程写入）；本地主机保持默认 `enabled=false`。

## 4. 远程传输协议（Agent Gateway v1）

### 4.1 传输栈

- **连接**：Agent 作为 TLS 客户端主动连接 `wss://<gateway>/agent/v1/connect`；TLS 1.3 + mTLS，ALPN `rspanel-agent/1`；Server 证书主机名校验；Agent 客户端证书必须匹配签发 CA 且 SAN `urn:rspanel:host:<host_id>` 存在于 `hosts` 且状态非 retired/disabled/revoked。
- **多路复用**：单条 WSS 长连接上承载逻辑流（logical stream），使用**二进制帧**（大端）：

```text
+--------+--------+----------------+----------------+------------------+
| ver(1) | type(1)| flags(2)       | stream_id(4)   | length(4)        |
+--------+--------+----------------+----------------+------------------+
| payload (length bytes)                                             |
+--------------------------------------------------------------------+
```

  - `ver=1`；`type`：`0x01 HELLO`、`0x02 RPC_REQUEST`、`0x03 RPC_RESPONSE`、`0x04 EVENT_SUBSCRIBE`、`0x05 EVENT`、`0x06 STREAM_OPEN`、`0x07 STREAM_DATA`、`0x08 STREAM_CLOSE`、`0x09 CANCEL`、`0x0A PING`、`0x0B PONG`、`0x0C ERROR`、`0x0D FLOW_UPDATE`。
  - `stream_id` 由发起方分配（Server 为奇数、Agent 为偶数，0 保留给连接级控制如 PING/HELLO）；同一连接内唯一，结束/取消后回收（短时防重）。`flags` 保留/分片/结束位。
  - 单帧上限默认 1 MiB（文件/终端数据流由 `STREAM_DATA` 分片，≤ 64 KiB payload）；连接级窗口流控（`FLOW_UPDATE`），每流与连接有界缓冲；超限/违规关闭连接并记录。
- **语义复用 v1 协议**：`RPC_REQUEST/RESPONSE` 载荷为既有 JSON-RPC 2.0 信封及 `meta`（新增 `host_id`，Agent 校验其等于自身证书身份，不匹配返回 `host_mismatch`）；`EVENT_SUBSCRIBE/EVENT` 承载 SSE 事件信封（`{topic,type,ts,payload}`，payload 带 `host_id`）；`STREAM_*` 承载终端字节/控制、文件内容分片与长任务流式日志/进度；取消通过 `CANCEL` 映射到 Agent 能力取消令牌。
- **连接生命周期**：
  - `HELLO`（Agent→Server，连接后首帧）：`{protocol:"v1", protocol_version:"1.0.0", agent_version, build, host_id, boot_id, os, arch, min_server_version, max_server_version, capabilities}`；Server 校验身份与兼容矩阵后回复 `HELLO_ACK`（含协商结果、心跳间隔、订阅上限）。不兼容则关闭并记录（`protocol_mismatch`/`agent_out_of_date`）。
  - 心跳：双方每 10s `PING/PONG`；连续 3 次未响应视为断连；断连后 Server 将主机关联 Job 标记为待对账（见 §7）。
  - 重连：指数退避 + 抖动（1s→2s→…→30s 上限）；重连后重新 `HELLO`，Server 根据连接 `instance_id` 重新订阅；客户端证书到期前 14 天自动向注册接口轮换（mTLS 认证旧证书或 renewal token）。
  - 限流：Gateway 每主机并发连接限制（默认 1 主连接 + 1 轮换过渡）、注册接口按 IP/全局限速、帧速率/未完成请求上限；异常断开与认证失败记录安全日志并可触发告警。
- **本地 UDS 与远程统一的 `AgentTransport`**：`rspanel-agent-client` 提供 `AgentTransport` trait（`call(method, params, meta)`、`subscribe(topics)`、`open_stream(kind, params)`、`health/capabilities`）；`UnixSocketTransport` 封装现有 UDS HTTP/1.1/SSE/WS；`GatewayTransport` 把同一调用映射为上述多路复用帧。业务层只依赖 trait 与 `AgentRegistry`（按 `host_id` 路由），不感知底层传输。

### 4.2 版本协商与能力矩阵

- `/health/v1` 与 `HELLO` 返回扩展字段：

```json
{
  "protocol": "v1",
  "protocol_version": "1.0.0",
  "agent_version": "0.2.0",
  "build": "git-sha/date",
  "host_id": "0190f3c4-...",
  "os": { "id": "debian", "version_id": "12" },
  "arch": "aarch64",
  "min_server_version": "0.2.0",
  "max_server_version": "0.3.x",
  "capabilities": {
    "files": { "version": 1, "methods": ["files.list", "files.stat", "..."] },
    "sites": { "version": 1, "methods": ["sites.apply", "..."] },
    "containers": { "version": 1, "installed": true, "methods": ["containers.list", "..."] }
  }
}
```

- **兼容策略**：Agent 协议主版本 `1` 保持不变；同主版本内仅做向后兼容增量（新增可选字段/方法）。Server 支持协议 `1.x` 且 `min_server_version <= server_version <= max_server_version`；Server 按主机缓存能力清单，缺失方法时区分 `dependency_missing`（宿主未安装组件/后端）与 `agent_out_of_date`（Agent 版本过旧不支持该方法），并在 UI 禁用/提示升级。
- **方法级能力**：`rspanel-proto` 维护 `CapabilityCatalog`（方法 → 最低协议/Agent 版本、所需宿主能力）；契约测试校验文档方法表、方法白名单与 Catalog 一致。
- **滚动升级**：允许机群内 Agent 版本偏斜在兼容窗口内存在。主机升级 Job（`hosts.agent_upgrade`）：排空该主机新 Job/连接新会话 → 等待进行中操作结束或超时取消 → 安装签名 Agent-only 包（来自配置的包源/分发通道，校验签名/哈希）→ 重启 Agent → 新连接 `HELLO` 成功且能力检查通过则完成；失败在宽限期内自动回滚旧包并重连，期间主机标记 `upgrading`/`error` 并告警。Server 升级与 Agent 升级解耦（先 server 后逐台 agent）。

## 5. 主机上下文：数据模型与 API

### 5.1 数据模型（详见 [data-model.md](data-model.md)）

- **主机作用域实体**统一增加 `host_id`（逻辑外键 → `hosts.id`）：`sites`、`certificates`、`database_instances`（字段 `node_id` 表示执行主机，避免与 `listen_host` 冲突）、`database_accounts`（经实例继承但仍显式校验）、`app_stacks`、`jobs`、`audit_logs`、`alert_rules`（可选主机选择器）、`alert_events`、`backup_policies`（v0.2）、`cron_jobs`（v0.2）。
- **唯一约束按主机复合**：`sites(host_id, name)`、`sites` 同主机域名+端口冲突校验（跨主机默认允许，创建时给软提示；全局负载均衡域名由用户自行协调）；`certificates(host_id, name)`；`database_instances(host_id, engine, port)`；`app_stacks(host_id, name)`；Job 幂等键按 `(host_id, user_id, scope, key)`；`alert fingerprint` 含 `host_id`。
- **主机表扩展**：`hosts(id, name, status, transport, agent_version, protocol_version, os_info_json, labels_json, host_group_id, cert_fingerprint, cert_expires_at, machine_id, last_seen_at, enrolled_at, enrolled_by, retired_at, created_at, updated_at, version)`；新增 `host_groups`、`host_enrollment_tokens`（token_hash、expires_at、used_at、created_by、target_group/labels）、`host_certificates`（或主机表字段 + 吊销列表）。
- **数据库实例字段**：`database_instances.host_id`（执行/托管主机节点）+ `listen_host`（数据库服务监听/连接地址，默认 `127.0.0.1`）+ `port`；移除容易歧义的 `host`。
- **宿主绝对路径不下沉到控制面**：证书文件路径、站点受管目录、Stack 工作目录、数据库数据目录由 Agent 按自身配置与受管 ID 解析；Server 只保存逻辑 ID、期望配置与从 Agent 状态回传的 `observed_json`（只读展示/漂移判断），不作为控制面 IO 路径。
- **迁移**：新增 `hosts` 初始行 `id='local'`；所有既有表新增 `host_id NOT NULL DEFAULT 'local'`（回填历史数据）后移除全局唯一、建立复合唯一；详见迁移策略（只增不破坏）。

### 5.2 API 约定

- **主机级资源**统一路径：`/api/v1/hosts/{host_id}/overview`、`/metrics`、`/processes`、`/services` 等（v0.1 文档中的 `local` 即 `{host_id}` 的默认值）；`/api/v1/hosts` 列表/注册/审批/禁用/退役/健康状态。
- **控制面资源集合**（`/sites`、`/certificates`、`/database-instances`、`/app-stacks`、`/jobs`、`/audit-logs`、`/alert-rules` 等）：
  - 创建/变更请求的 DTO **必须携带 `host_id`**（v0.1 唯一有效值 `local`；前端由主机上下文选择器填充）；响应资源包含 `host_id`。
  - 列表接口支持 `?host_id=` 过滤（默认返回当前用户可见的全部主机资源；多机 UI 默认传当前主机）；跨主机聚合接口单独定义（如 `/hosts/summary`）。
  - 文件与终端等路径/流式接口通过请求体或 query 携带 `host_id`（如 `POST /terminal/sessions {host_id,...}`、`GET /files/list?host_id=&path=`）；服务端在创建 session 时绑定 host 并校验后续 WS/流归属，禁止中途切换主机。
- **Job / 审计 / 事件**：`jobs.host_id` 必填；Job API 返回 `host_id`；审计记录 `host_id`（系统级审计可空）；所有宿主相关 SSE 事件 `payload` 含 `host_id`，`/api/v1/events` 支持 `host_id` 过滤参数（按用户主机权限校验）；SSE topic 保持 `host`、`job`、`resources` 等并按主机过滤。
- **RPC `meta`**：新增必填 `host_id`；本地 UDS Agent 校验 `host_id == local`（或配置的自身 host_id）；远程 Gateway 已在连接认证时绑定 `host_id`，Agent 再校验请求 `meta.host_id` 与证书 SAN 一致，不一致返回 `host_mismatch`。
- **就绪与错误**：`/readyz` 只反映控制面就绪（迁移完成、EventBus/调度器/插件管理器运行、Gateway 配置有效若启用）；**单个主机离线不影响 `/readyz`**。主机健康通过 `GET /api/v1/hosts/{id}/health` 与 `/hosts` 摘要获取。`agent_unavailable`/`host_offline` 仅针对目标主机返回，Problem Details 增加 `host_id` 字段。

### 5.3 前端主机上下文

- 顶部栏主机选择器（v0.1 仅显示 `local`；多机时列出可见主机与在线状态、支持按最近使用/主机组筛选）；当前主机存入路由/URL 上下文（如 `/hosts/{host_id}/...`）或持久化 UI 状态，切换主机刷新当前主机作用域查询；跨主机总览页（`/dashboard`）单独定义聚合指标。
- 终端/文件/站点/数据库/容器/应用创建表单自动携带当前 `host_id` 并明确展示目标主机；离线主机禁用写操作并提示原因。
- 插件 UI 桥传递当前 `host_id`，插件调用受主机范围授权约束（见 §10）。

## 6. 主机范围授权与信任边界

### 6.1 RBAC 主机范围

- `user_roles` 扩展为绑定（或新增 `role_bindings`）：`(user_id, role_id, scope_type, scope_id)`；`scope_type`: `global`（全部主机，v0.1 默认）/`host_group`/`host`。同一用户可有多条绑定，权限为并集；`super_admin` 始终全局。
- 主机组：`host_groups(id, name, description)` + `hosts.host_group_id`（单宿主可归属一个主组，或通过 `host_group_members` 多对多，规划选择多对多 `host_group_members` 以支持批量；v0.2 实现时定稿表结构并同步 data-model）；组嵌套不做（避免权限环）。
- API Token 增加 `host_scope_json`（`all` 或 host/group ID 列表）与权限 scope 交集；插件权限字符串带主机范围（见 §10）；用户对目标主机的有效权限 = 角色绑定权限 ∩ token 范围 ∩ 插件授权范围。
- 危险操作（主机退役、SSH/防火墙、终端、批量操作）按主机确认并审计，审计记录包含 `host_id`。

### 6.2 信任根与边界

- **单控制面是机群信任根**：server 持有 CA 私钥、主密钥、所有主机证书/连接与业务权限。server 完全失陷时攻击者可向所有在线主机下发白名单能力（root 级风险）。本设计**明确接受**该风险（单机自托管面板的运维模型），但通过以下措施控制影响：
  1. server 以非特权用户运行并严格沙箱（`ProtectSystem=strict` 等），CA 私钥 root 0600（由 systemd 通过受限交接或专用最小权限 helper 使用，避免 server 直接读写 CA 私钥；v0.2 实现时评估在 Gateway 进程内持有或独立 CA helper）。注：若 Gateway 与 server 同进程，CA 私钥访问需最小化（仅启动/签发时短暂读取，或拆分 `rspanel-gateway` 为独立受限进程；列为 M7 设计细化点并在实现前评审）。
  2. 主机范围 RBAC/Token/插件授权（最小权限，避免全局 operator）。
  3. Agent 本地策略与操作围栏（见 §7）；不暴露任意 shell；配置变更校验与回滚；审计转发/本地日志留存。
  4. 支持可选 `hosts` 级紧急只读/禁用开关（运维 break-glass：管理员在主机本地禁用 agent 或直接通过控制台操作）。
- 远程 Agent 被攻陷：仅影响其所在主机与已授权给该主机的资源；不能伪造其他 `host_id`（证书绑定 + Gateway 校验）或直接访问控制面元数据库；Server 可立即吊销证书/断开连接。
- 已知边界：控制面失陷、CA 私钥泄露、已获合法主机证书的恶意主机在自身主机上的 root 操作，以及 Gateway 被 DoS 的可用性风险；详见 [security-model.md](security-model.md)。

## 7. Job、操作围栏与断连对账（多机强化）

远程网络使超时/断连成为常态，Job 模型在原 [detailed-design.md](detailed-design.md) §5 基础上强化：

- **Job 字段**：`host_id`；`operation_id`（每次执行唯一）；`fencing_token`（单调递增/随机高熵，Agent 校验旧 token 失效）；状态增加 `reconciling`（Server 与 Agent 连接中断或超时但无法确认是否执行）。
- **Agent 操作日志**：Agent 在 `/var/lib/rspanel/agent/operations/<operation_id>.json`（root 0600，仅保留有限时间/条数）持久化最小执行状态：`operation_id/job_id/host_id/method/params_hash/state(started|succeeded|failed)/started_at/deadline/result_summary`。这不是业务状态，用于崩溃恢复与断连对账；重启后加载未完成操作并标记可对账。
- **执行协议**：Server 发起变更调用时携带 `operation_id` + `fencing_token`；Agent 对同一操作 ID/目标幂等接受/拒绝重复；若收到更旧 fencing token 拒绝 `stale_operation`；操作完成写最终状态。Server 超时/断连时将 Job 置为 `reconciling`（不自动失败/重试），重连后调用 `operations.status(operation_id)` / `operations.list` 对账：成功→`succeeded`，失败→`failed`，不存在→标记 `failed(not_executed)` 或按幂等策略重试（仅明确幂等的操作允许自动重试，非幂等必须人工触发新 attempt）。
- **Job 恢复**：Server 崩溃后租约过期的 Job 进入 `reconciling`（不是直接 failed），等 Agent 重连对账；超时上限后标记 `failed(reason=reconcile_timeout)` 并保留可人工重新对账入口。
- **调度并发**：按主机维度的信号量与目标锁（`host_id + kind`、`host_id + target_type + target_id`），全局限制仍用于全局独占操作（如单机数据库安装）；主机离线时其队列暂停（可配置快速失败），不影响其他主机。
- **取消**：`CANCEL` 帧/方法传播到 Agent 取消令牌；跨主机取消确认后进入终态；连接中断时取消意图持久化，重连后先取消再对账。
- **SSH 等配置回滚事务持久化**：待确认变更（旧/新配置备份、哈希、截止时间、确认 token 哈希、operation_id、host_id）原子写入 `/var/lib/rspanel/agent/pending/<op>.json`（root 0600）。Agent 启动时扫描：已过期→立即回滚并记录；未过期→恢复定时器；确认接口校验 token + 当前配置哈希一致。保证 Agent 崩溃/systemd 重启/控制面断连时仍自动回滚。

## 8. 监控、告警、审计与事件

- **指标**：`metric_rollups` 按 `host_id` 隔离；指标定义增加语义类型（`gauge`/`rate`/`counter`）与聚合规则（见 [data-model.md](data-model.md) §3.5 与 [host-monitoring.md](modules/host-monitoring.md)）：只存有意义的 gauge/rate/min/max/avg/last；累计计数器不直接求平均，速率在 Agent/Server 入口按差分转 rate 后入库；跨主机聚合按指标语义显式定义（容量/流量/进程数用 sum，百分比/负载用加权 avg 或按约定，温度/使用率峰值用 max）。
- **告警**：规则包含 `host_selector`（`all`/`host_group:<id>`/`host:<id>`），事件 `host_id` 可空（全局事件如控制面异常），`fingerprint` 包含 `host_id`；`agent_offline` 按主机心跳与宽限期评估；通知内容包含主机名/`host_id`；主机退役/删除时处理关联规则（禁用/保留提示）。
- **审计**：`audit_logs.host_id` 记录操作目标主机；按主机过滤/导出；主机注册/审批/轮换/吊销/退役/升级均为审计动作。
- **SSE**：`/api/v1/events` 支持 `host_id` 过滤并校验权限；事件 payload 带 `host_id`；订阅上限按连接/用户/主机；主机离线/在线状态作为 `host` 主题事件。

## 9. 插件主机范围与能力

- **统一能力 ID**（去掉历史文档中的歧义命名）：`capability:<capability-id>@<scope>`，`scope` 为 `all`、`host:<host_id>` 或 `group:<host_group_id>`；示例：
  - `capability:host.metrics.read@all` → Agent 方法 `host.metrics.snapshot` / `host.metrics.range`
  - `capability:containers.read@host:<id>` → `containers.status` / `containers.list`
  - `capability:sites.read@group:<id>` → `sites.list_servers` / `sites.status`
  - 完整映射表由 `rspanel-proto` 的 `CapabilityCatalog` 维护并在 [plugin-system.md](modules/plugin-system.md) 登记；高风险写入/终端/文件/固件/包管理不向插件开放 v0.1/v0.2。
- **解析与校验**：Server 在每次插件能力调用时解析目标 `host_id`（插件请求/UI 桥必须显式携带），校验插件已获授权范围、授权用户对目标主机有对应权限（取交集），再经 `AgentRegistry` 路由；调用审计记录插件 ID、能力 ID、host_id、结果。
- **插件 RPC/UI**：`POST /api/v1/plugins/{id}/rpc` 请求体包含 `host_id`（可选用于纯控制面方法）；UI 桥消息携带当前主机上下文；插件页面展示明确的当前目标主机，不隐式操作全部主机。
- **manifest 权限**仍由管理员安装/升级时确认；新增主机范围权限按逐项批准。

## 10. 版本升级与兼容

- **Server/Agent 版本偏斜**：见 §4.2；Server 保持至少跨一个 minor 的 Agent 兼容窗口；`/health/v1` 与方法级能力驱动 UI/API 错误区分。
- **Agent-only 包**：打包提供 deb/rpm/pacman 的 agent-only 安装包（远程主机不需要 server/front 资源）；支持 `rspanel-agent enroll` 注册、证书轮换、`--gateway` 配置写入；systemd 单元仅 `rspanel-agent.service`。
- **滚动升级**：`hosts.agent_upgrade` Job（批量时按主机串行/分批，失败暂停），排空/等待/重启/健康检查/失败回滚；Server 升级包同时包含升级后的本地 Agent（自动重启本地 agent）。
- **兼容测试**：契约测试覆盖当前 Server 与上一 minor Agent 的协议兼容；CI 可运行协议 golden 用例；发布前在矩阵主机验证注册/重连/升级/回滚。

## 11. 部署、网络与容量

- **Gateway 端口**：默认 `0.0.0.0:7443`（仅启用多机时监听），防火墙仅对受管主机网段/VPN 开放；不置于常规 HTTP 反向代理之后；TLS 由 Gateway 直接终止（mTLS）。
- **Agent 出站**：远程主机只需出站访问 Gateway 端口；无需入站端口/NAT 映射。若处于代理环境，Agent 支持 `HTTPS_PROXY`（经 `CONNECT` 到 Gateway，仍强制 mTLS）；配置项 `[remote].proxy` 可选。
- **时间同步**：证书有效期/注册 token 依赖主机时钟；Gateway 对时钟偏差过大（如 >5 分钟）给出明确错误并记录（不放松校验），要求主机启用 NTP。
- **容量目标**（M7 验收基准，初值）：单 server/普通 4C8G 硬件支持 ≥100 台在线主机心跳/指标（1s 采样批量汇总）、≥20 个并发终端/文件流、≥50 个并发 Job；连接内存 ≤ 512 KiB/空闲主机；指标写入批量与保留策略复用单机设计；压测脚本与结果记录在 `docs/archive/`。
- **备份**：控制面备份需包含元数据库（含主机/证书登记）、`master.key` 与 Gateway CA 密钥/证书（加密离线保存）；Agent 端操作/待确认日志为临时状态并在恢复时对账。

## 12. 测试与验收要点（M7/M8）

- 单元/契约：帧编解码/多路复用/流控/取消、`HELLO` 版本协商、能力目录映射、主机上下文 DTO/OpenAPI、证书 SAN 校验、enrollment token 生命周期、告警 fingerprint/主机选择器。
- 集成（fake Gateway/Agent）：注册→审批→mTLS 连接→RPC/事件/流；断线重连/指数退避；超时→`reconciling`→重连对账；旧 fencing token 拒绝；证书轮换/吊销；版本偏斜/能力缺失/`agent_out_of_date`；主机离线不影响 `/readyz` 与其他主机操作。
- 安全：错误 token/过期/重放/伪造 host_id/过期证书/吊销后连接/CA 校验失败/未授权主机范围 RBAC/Token/插件调用/跨主机越权；Gateway 限流/畸形帧/超长帧/DoS 基础。
- 系统：in-systemd 容器/VM 双主机环境验证真实注册、远程终端/文件、远程站点/数据库/容器操作、Agent 滚动升级与回滚、SSH 回滚事务崩溃恢复（`kill -9` agent 于确认窗口）。
- 文档：本文件、architecture/protocols/data-model/security/api 与模块文档、部署/用户手册、ADR-0013 同步；验收记录与未覆盖项如实归档。
