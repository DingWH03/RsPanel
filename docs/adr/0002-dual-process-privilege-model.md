# ADR-0002: 非特权控制面 + root Agent 双进程权限模型

- 状态：Accepted
- 日期：2026-12-29
- 相关文档/代码：[security-model.md](../security-model.md)、[protocols.md](../protocols.md)、[modules/privileged-agent.md](../modules/privileged-agent.md)

## 背景

管理服务器需要执行 root 级操作（systemd、包管理、Nginx/sshd 配置、防火墙、Docker、数据库安装、文件/终端等）。若直接把 Web 服务以 root 运行，任何 Web 框架漏洞、XSS 后利用、插件缺陷都可能直接获得整机 root 权限。用户明确选择 **非特权 API + root Agent 双进程**，同时部署形态为单机优先、预留 Agent 协议以支持未来多节点。

## 决策

- **`rspanel-server`**：系统用户 `rspanel`（无登录、无 sudo、不在 docker 组）运行；负责 Web API/SPA、认证/RBAC/CSRF、业务编排、Job、元数据库、审计、告警、插件沙箱（WASM）。不直接执行系统命令或访问宿主配置。
- **`rspanel-agent`**：root 运行；本地模式仅监听 Unix Domain Socket `/run/rspanel/agent.sock`（目录 0750 root:rspanel，由 tmpfiles 创建；socket 0660）；接受连接时通过 `SO_PEERCRED` 校验调用方 UID 为 `rspanel`；**不监听任何入站 TCP 端口**。多机扩展（[ADR-0013](0013-multi-host-agent-gateway.md)）中远程 Agent 仍不监听入站端口，仅主动出站 mTLS WSS 连接控制面 Agent Gateway（7443）。
- **协议**：UDS 上 HTTP/1.1：JSON-RPC 2.0 一元调用（`/rpc/v1`）、SSE 事件（`/events/v1`）、终端 WebSocket（`/ws/v1/terminal/{id}`）、文件流（`/files/v1/content`）；方法按命名空间白名单注册，参数 schema 与安全校验在 Agent 本地执行。协议包含版本握手与能力发现。
- **扩展**：`rspanel-agent-client` 抽象 `AgentTransport` 并提供 `AgentRegistry` 按 `host_id` 路由；v0.1 仅实现本地 UDS（`local`），多机通过出站 mTLS Gateway 与 `hosts` 多行扩展（详见 ADR-0013 与 [multi-host.md](../multi-host.md)），不在业务层硬编码本机路径。
- **特权操作约束**：Agent 不提供通用 shell/exec RPC；外部命令经统一 CommandRunner（参数数组、受控环境、超时、输出上限、禁止 shell 拼接）；配置变更采用校验/备份/应用/健康检查/回滚模式；操作带 `operation_id`/`fencing_token` 围栏并持久化最小操作日志，SSH 等待确认事务持久化并在启动时恢复回滚。

## 后果

### 正面

- 权限最小化：server 被攻陷（含插件逃逸）不会直接获得 root（但可经白名单能力调用 Agent，范围受限于能力与参数校验）。
- 边界清晰、便于测试：server 可用假 Agent 集成测试；Agent 领域模块可独立测试与复用。
- 为未来多节点 Agent 预留自然边界。

### 代价/风险

- 进程通信/协议/版本协商/错误映射带来额外工程复杂度；两进程需协同升级与重启。
- server 用户仍可读取元数据库与主密钥（见 [security-model.md](../security-model.md) §5 已知边界）；Agent 根权限仍是高价值目标。
- UDS 无传输加密，依赖本机文件权限与 peer 凭据；跨主机需另加 mTLS。

### 缓解

- 能力白名单与参数校验、路径安全库、禁止任意命令、审计与安全测试；Agent 日志脱敏。
- server 侧沙箱 systemd 单元（`ProtectSystem=strict`、`NoNewPrivileges`、最小写路径）；主密钥文件权限 0600。
- 同包发布 server/agent，启动时协议版本检查；契约测试保障兼容。

## 备选方案

| 方案 | 放弃原因 |
|------|----------|
| 单进程以 root 运行（1Panel 传统形态） | 攻击面过大，Web/插件漏洞直接 root；不满足安全目标 |
| 普通用户 + 按需 sudo/polkit 提权 | 依赖发行版策略、交互复杂；难以统一控制与审计 |
| 控制面与 Agent 从 v0.1 即网络分离（多节点） | 首期过度复杂；单机优先且已预留协议扩展 |

## 验证

- 自动测试/检查：UDS 权限/`SO_PEERCRED` 非授权 UID 拒绝测试；未知方法/非法参数/路径穿越/命令注入测试；server 集成测试使用假 Agent 覆盖超时/断连/能力缺失；编译依赖检查确保 server 不依赖特权领域 crate。
- 手工/跨平台待验证项：Debian/Ubuntu、Fedora 系、Arch 的 systemd 环境安装与 socket 权限验证。
