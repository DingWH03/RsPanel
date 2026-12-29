# ADR-0013: 多机扩展采用出站 mTLS Agent Gateway 与统一主机上下文

- 状态：Accepted
- 日期：2026-12-30
- 相关文档/代码：[multi-host.md](../multi-host.md)、[architecture.md](../architecture.md)、[protocols.md](../protocols.md)、[data-model.md](../data-model.md)、[security-model.md](../security-model.md)、[ADR-0002](0002-dual-process-privilege-model.md)、[ADR-0012](0012-job-model-and-realtime-events.md)

## 背景

v0.1 以单机本地 Agent + UDS 为基线，但用户要求文档同时具备扩展多机的设计。直接把本地 Agent 改成监听 TCP + mTLS 会带来 NAT/防火墙问题、攻击面扩大及大量身份/证书/版本兼容缺口；同时现有数据模型、API、Job、审计、告警、插件与 RBAC 都默认单 Agent/单主机，若不统一设计主机上下文，多机扩展会导致数据二义性与越权风险。评审还发现 Job 断连重试、SSH 回滚持久化、元数据保存宿主路径等单机设计缺陷会在多机网络环境下放大。

## 决策

1. **控制面单实例 + 多 Agent，Agent 仍不监听入站端口**：控制面内新增 Agent Gateway（监听 mTLS 端口，默认 7443）；远程 Agent 主动出站连接 `wss://<gateway>/agent/v1/connect`（TLS 1.3 + mTLS + 多路复用二进制帧）。本地 `local` 主机继续使用 UDS + `SO_PEERCRED`。`AgentTransport` 抽象统一 UDS 与 Gateway 两种传输，业务层通过 `AgentRegistry`（按 `host_id`）路由。
2. **主机身份与证书**：控制面为每台主机生成不可变 `host_id`（UUIDv7，本地保留 `local`）；通过一次性、短期（10 分钟）enrollment token + CSR 注册，签发绑定 `urn:rspanel:host:<host_id>` 的客户端证书（90 天有效，自动轮换，可吊销）；Agent 校验 Gateway 服务端证书/主机名；内部 CA 私钥与主密钥同等保护（0600/root，最小权限访问）。`machine_id` 仅作为属性用于克隆/重装提示。
3. **主机生命周期**：`pending → online/offline/disabled/retired` 状态机、心跳（10s）与离线宽限（30s）、审批策略（默认人工批准，可显式自动批准）、禁用/退役/吊销、重装换新 ID 的替换流程。
4. **统一主机上下文**：所有宿主作用域实体增加 `host_id` 并改为按主机复合唯一（`database_instances` 拆分为 `host_id` 节点 + `listen_host` 连接地址）；控制面元数据不保存受管宿主绝对路径（由 Agent 解析并回传观察值）；主机级 API 使用 `/hosts/{host_id}/...`，资源 API 创建必填 `host_id`、列表支持过滤；Job/审计/事件/终端/文件会话绑定 `host_id`；`/readyz` 只表示控制面就绪，主机离线按目标主机返回 `host_offline`（带 `host_id`）。
5. **主机范围权限**：角色绑定/API Token/插件授权增加主机/主机组范围（v0.1 全部为 global/all）；明确单控制面为机群信任根并记录已知边界、控制措施与 break-glass 方向。
6. **远程 Job 可靠性**：引入 `operation_id` + `fencing_token`、Agent 最小持久化操作日志、Server 侧 `reconciling` 状态与重连对账；非幂等操作禁止自动重放；Job 调度按主机队列/锁与全局锁分层；SSH 等待确认事务原子持久化并在 Agent 启动时恢复/回滚。
7. **能力与版本**：`/health/v1` 与 `HELLO` 返回协议 semver、Agent 构建信息、`min/max_server_version`、OS/架构与方法级能力；区分 `dependency_missing` 与 `agent_out_of_date`；Agent-only 安装包与支持排空/健康检查/回滚的滚动升级 Job。
8. **插件主机范围**：统一能力 ID 为 `capability:<id>@<all|host:<id>|group:<id>>`（如 `capability:host.metrics.read@all`），Server 逐次解析目标 `host_id` 并校验插件授权与用户主机权限交集；插件 RPC/UI 桥显式携带主机上下文。
9. **阶段**：v0.1 仅本地主机但数据模型/API/协议从开始就带主机维度（迁移回填 `local`）；M7（v0.2）实现多机基础，M8（v0.3）实现主机组/批量/告警与插件范围运营；多控制面 HA 不在当前范围。

## 后果

### 正面

- 远程 Agent 不需要入站端口，适配 NAT/云安全组；无需在安全组暴露 Agent 端口。
- 主机身份由证书强绑定，防止伪造/横向冒充；统一 `host_id` 消除了多主机下数据/审计/告警歧义。
- 网络不稳定时的 Job/SSH 操作不会因 Server 崩溃或超时产生静默重复执行；滚动升级与版本偏斜可控。

### 代价/风险

- 实现复杂度显著上升：Gateway 多路复用、PKI/证书生命周期、Agent 持久化操作日志、主机范围授权、主机上下文全链路改造、版本兼容矩阵。
- 控制面仍是机群信任根；CA 私钥若与 server 同权限被窃取可签发任意主机证书，因此 CA 私钥保护与 server 沙箱/隔离尤为关键。
- 多路复用与 mTLS 连接带来内存/延迟开销；远程文件/终端流需流控与限流。
- 策略/审批/升级/对账增加运维流程，需要清晰 UI/文档与测试矩阵。

### 缓解

- 分阶段实现（v0.1 仅预留数据/接口；M7 基础多机；M8 运营能力），每阶段以 [multi-host.md](../multi-host.md) §12 验收。
- CA 私钥最小权限/独立 helper 或进程隔离在 M7 实现前评审定稿；证书自动轮换与吊销；Gateway 限流/告警。
- 操作围栏/对账、非幂等禁止自动重试、SSH 事务持久化；跨版本契约测试与滚动升级回滚。
- 明确文档化单控制面信任根与已知边界，避免夸大安全保证。

## 备选方案

| 方案 | 放弃原因 |
|------|----------|
| 远程 Agent 监听 TCP + mTLS（Server 主动连 Agent） | 需要每台主机开放入站端口/NAT 映射，攻击面更大；跨 NAT/云环境不可达 |
| SSH-only 无 Agent 纳管 | 每次操作建 SSH、权限/审计/流式体验差；与现有 Agent 能力模型重复且难统一 |
| 保持单机并禁止多机 | 不满足用户对多机扩展设计的要求 |
| 多控制面/集群控制面从一开始设计 | 复杂度超出单机优先定位；单控制面信任模型已明确接受 |
| 静态共享 token 认证远程 Agent | 无法绑定主机身份、难轮换/吊销、泄露影响全局，安全不足 |

## 验证

- 自动测试/检查：多路复用帧编解码/流控/取消、`HELLO` 版本协商、能力目录映射、证书 SAN/吊销校验、enrollment token 生命周期、主机上下文 DTO/OpenAPI、`reconciling` 对账/fencing token 测试、主机范围 RBAC/插件权限测试、SSH 回滚持久化崩溃恢复测试。
- 手工/跨平台待验证项：systemd 容器/VM 双主机注册/审批/远程操作/断线重连/Agent 滚动升级与回滚/证书轮换与吊销；容量基准（≥100 主机）与未覆盖平台记录在验收归档。
