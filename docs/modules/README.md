# 模块设计总览

本文是 RsPanel 各模块设计文档的地图与共同约定。每个模块文档给出：职责与边界、依赖关系、核心数据/状态、对外接口（浏览器 API / Agent RPC / 事件）、权限与审计、异常与安全约束、v0.1 验收要点与后续事项。

## 1. 模块地图

```mermaid
flowchart TB
    subgraph Shared["共享契约"]
        CORE["core-contracts<br/>领域模型 / 权限 / 配置"]
    end
    subgraph ServerSide["rspanel-server（非特权）"]
        API["server-api<br/>HTTP / WS / SSE / 应用服务"]
        RBAC["users-rbac<br/>认证 / 角色 / 会话"]
        AUD["audit-alerts<br/>审计 / 告警 / 通知"]
        PLUG["plugin-system<br/>WASM 宿主"]
        FRONT["frontend（web/）"]
        STOR["rspanel-storage<br/>元数据库 / 密钥"]
    end
    subgraph AgentSide["rspanel-agent（root）"]
        AG["privileged-agent<br/>UDS 能力服务"]
        HOST["host-monitoring"]
        TF["terminal-files"]
        SITES["sites-proxy"]
        DB["databases"]
        CONT["containers-apps"]
        SEC["security-firewall"]
        LOGS["logging<br/>固定磁盘日志/压缩归档/日志中心<br/>（N1）"]
        SCHED["scheduler-backup<br/>（v0.2）"]
    end

    FRONT -->|REST / SSE / WS| API
    API --> RBAC
    API --> AUD
    API --> PLUG
    API --> STOR
    API --> LOGS
    API -->|agent-client| AG
    AG --> HOST & TF & SITES & DB & CONT & SEC & LOGS
    SCHED -.->|server 侧编排| API
    RBAC & AUD & API & AG & HOST & TF & SITES & DB & CONT & SEC & LOGS --> CORE
```

## 2. 模块文档索引

| 模块 | 进程 | Crate/目录 | 文档 | 核心内容 |
|------|------|------------|------|----------|
| 核心契约 | 共享 | `rspanel-core`、`rspanel-proto` | [core-contracts.md](core-contracts.md) | 领域模型、错误码、权限常量、配置结构、DTO/协议模型 |
| Web 服务与业务编排 | server | `rspanel-server` | [server-api.md](server-api.md) | 路由、中间件、应用服务、Job、EventBus、静态资源、设置/系统接口 |
| 特权代理 | agent | `rspanel-agent`、`rspanel-agent-client` | [privileged-agent.md](privileged-agent.md) | 本地 UDS / 远程出站 mTLS 身份、能力注册/校验、操作围栏、恢复持久化、生命周期 |
| 多机扩展设计 | server+agent | `rspanel-gateway`（M7+） | [../multi-host.md](../multi-host.md) / [ADR-0013](../adr/0013-multi-host-agent-gateway.md) | Agent Gateway、主机注册/证书、`host_id` 上下文、主机范围权限、版本兼容/滚动升级 |
| 主机概览与监控 | agent + server | `rspanel-host`、`rspanel-storage` | [host-monitoring.md](host-monitoring.md) | 指标采集、进程、systemd 服务、历史汇总与查询 |
| 日志中心与归档 | agent + server | `rspanel-server`、`rspanel-agent`、`rspanel-host` | [logging.md](logging.md) | N1 规划：面板/服务/站点/容器固定日志查看、gzip 轮转归档、少量 SQL 审计/Job 日志、`logs:read/manage` |
| 终端与文件 | agent | `rspanel-terminal`、`rspanel-fs` | [terminal-files.md](terminal-files.md) | PTY 会话与 WS、路径安全、文件读写/上传下载/归档 |
| 网站与反向代理 | agent | `rspanel-sites`、`rspanel-pkg` | [sites-proxy.md](sites-proxy.md) | Nginx/OpenResty 管理、站点模型、配置渲染/校验/回滚、证书/ACME（按 host_id） |
| 数据库管理 | agent | `rspanel-database`、`rspanel-pkg` | [databases.md](databases.md) | MySQL/MariaDB、PostgreSQL、Redis 安装/实例/数据库/账号授权 |
| 容器与应用商店 | agent | `rspanel-container` | [containers-apps.md](containers-apps.md) | Docker 资源、Compose stack、独立应用商店仓库/多源同步与模板生命周期（仓库格式见 [app-store-repository.md](../app-store-repository.md)） |
| 防火墙与安全 | agent | `rspanel-security`、`rspanel-pkg` | [security-firewall.md](security-firewall.md) | UFW/firewalld、SSH 加固与回滚确认、fail2ban、基线检查 |
| 用户与 RBAC | server | `rspanel-server`、`rspanel-storage` | [users-rbac.md](users-rbac.md) | 用户/角色/权限、登录/TOTP、会话、API Token、初始化 |
| 审计与告警 | server | `rspanel-storage`、`rspanel-alerts` | [audit-alerts.md](audit-alerts.md) | 审计查询/导出、告警规则评估、SMTP/Webhook 通道与投递 |
| 插件系统 | server | `rspanel-plugin` | [plugin-system.md](plugin-system.md) | WASM 组件、manifest、权限、host ABI、KV、UI iframe 桥、签名 |
| 前端 | 浏览器 | `web/` | [frontend.md](frontend.md) | React 架构、路由、状态、API 客户端、实时、i18n、UI 模式 |
| 计划任务与备份 | server + agent | `rspanel-scheduler`（预留） | [scheduler-backup.md](scheduler-backup.md) | v0.2 规划：Cron、备份/恢复、存储目标、保留策略 |

## 3. 全局约定

- **权限字符串**：`resource:action` 形式（含 `hosts:read/manage`），集中定义在 `rspanel-core::permissions`；完整列表、内置角色与主机范围绑定见 [users-rbac.md](users-rbac.md)。模块文档列出的 API 均需对应权限与目标 `host_id` 主机范围，未列出的敏感操作同样必须显式声明。
- **主机上下文**：所有宿主作用域数据/API/Job/审计/告警/事件/终端与文件会话/插件能力携带并校验 `host_id`（v0.1 唯一值 `local`）；多机完整设计见 [multi-host.md](../multi-host.md)。
- **审计动作**：`<resource>.<action>`（如 `files.write`、`sites.apply`、`containers.action`、`plugins.grant`）；模块文档给出主要审计动作与资源类型。
- **错误码**：浏览器 API 错误码统一 `snake_case` 并在 [api/README.md](../api/README.md) 与模块文档登记；Agent 错误码见 [protocols.md](../protocols.md) §4.3。
- **Agent RPC**：方法名 `<namespace>.<action>`，参数/结果为对象；模块文档给出参数要点，精确 schema 以 `rspanel-proto` 的 RPC 模型与 OpenAPI/JSON Schema 为准。
- **事件**：SSE 事件信封 `{topic,type,ts,payload}`，模块文档列出本模块发布/消费的事件 `type`。
- **异步优先**：会修改宿主状态且可能耗时的操作返回 202 + Job；模块执行函数必须可重入/可取消（按详细设计 §5）。
- **安全约束**：宿主路径不进入 server 业务逻辑；server 只通过 Agent 能力操作宿主；敏感信息脱敏与密钥引用规则见 [security-model.md](../security-model.md)。
- **文档同步**：实现新增/修改接口、错误码、权限或事件时同步对应模块文档与 `docs/api/openapi.json`。

## 4. 模块依赖摘要

| 模块 | 依赖 | 被依赖 |
|------|------|--------|
| core-contracts | 无（纯类型/策略） | 全部 |
| server-api | core、storage、agent-client、gateway、alerts、plugin | frontend |
| multi-host/gateway | core、proto、agent-client | server-api（M7+） |
| privileged-agent | core、proto、host、fs、terminal、pkg、sites、database、container、security | server-api（经 agent-client） |
| users-rbac | core、storage | server-api |
| audit-alerts | core、proto、storage | server-api |
| plugin-system | core、proto、storage、agent-client | server-api |
| frontend | OpenAPI 生成物（HTTP/SSE/WS） | — |
| scheduler-backup（v0.2） | core、proto、storage、agent-client | server-api |
| logging（N1） | core、proto、storage、agent-client、host/pkg/sites/container（经 Agent） | server-api、frontend |
