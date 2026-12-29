# RsPanel 术语表

| 术语 | 英文/标识符 | 说明 |
|------|-------------|------|
| 项目展示名 | RsPanel | 对外项目/产品名称；仓库、crate、二进制、系统路径等**技术标识符**保持小写/约定形式（`rspanel`、`rspanel-server`、`rspanel-agent`、`rspanel-ctl`、`rspanel-*` crate、`/etc/rspanel`、`/var/lib/rspanel`、`/run/rspanel`、`/opt/rspanel`、`rspanel_*` 包名、`rspanel.db`、`rspanel_session`、`RSPANEL_*`、`.rspanel-plugin`、`rspanel:plugin/*` WIT 包名、`rspanel.dev`、`rsp_`/`rp_` 前缀、`X-Rspanel-*` 头）；文档标题/产品自称/用户文案统一用 **RsPanel** |
| 主机 | host / `host_id` | 被管理的一台 Linux 主机；控制面生成的不可变 ID（UUIDv7，本地保留 `local`）；所有宿主作用域数据/API/Job/审计/告警/事件/会话/插件能力携带并校验该字段 |
| 主机组 | host group | 多机阶段用于主机范围授权与批量查看/操作的主机集合（M8） |
| 主机范围 | host scope | 角色绑定/API Token/插件权限的主机维度限制：`global`/`host_group`/`host`，或权限字符串后缀 `@all`/`@host:<id>`/`@group:<id>` |
| Agent Gateway | `rspanel-gateway`（M7+） | 控制面内的 mTLS 监听子系统（默认 7443）：远程 Agent 注册/审批、证书 SAN/吊销校验、连接注册表、多路复用帧、流控/限流；不通过普通 HTTP 反向代理暴露 |
| 出站 mTLS 长连接 | outbound mTLS WSS | 远程 Agent 主动发起的唯一网络连接；Agent 不监听入站 TCP 端口，适配 NAT/云安全组 |
| 注册令牌 | enrollment token | 一次性、高熵、TTL 10 分钟的远程主机注册凭证（仅存哈希）；配合 CSR 注册并由控制面签发主机证书 |
| 主机证书 | host certificate | 内部 CA 签发、SAN=`urn:rspanel:host:<host_id>` 的客户端证书（默认 90 天，自动轮换，可吊销）；Agent 私钥与 CA 私钥 root 0600 |
| 多路复用帧 | Gateway frames | 远程连接上承载 RPC/事件/流的有界二进制帧（`ver/type/flags/stream_id/length`），类型含 `HELLO/RPC_*/EVENT_*/STREAM_*/CANCEL/PING/PONG/ERROR/FLOW_UPDATE` |
| 操作围栏 | `operation_id` / `fencing_token` | 每次 Job 执行生成的唯一操作 ID 与高熵/单调围栏令牌；Agent 持久化最小操作日志并拒绝旧令牌（`stale_operation`），支持重连对账 |
| 对账状态 | `reconciling` | Job 在 Server 超时/断连/重启后无法确认结果时的状态；重连 Agent 后经 `operations.status/list` 确认成功/失败/未执行，非幂等操作禁止自动重放 |
| 指标语义 | gauge / rate / counter | 指标聚合分类：gauge/rate 入 `metric_rollups`（avg/min/max/last）；counter 累计值不直接平均，必要时差分转为 rate 后入库；跨主机聚合按语义 sum/avg/max |
| 插件 UI ticket | `ui_ticket` | 打开插件 iframe 前申请的短期 HMAC 凭证（绑定 user+plugin+version+过期），`/plugin-ui/<id>/<version>/...` 静态资源不依赖会话 Cookie |
| 规范能力 ID | capability ID | 插件可请求的只读 Agent 能力，格式 `capability:<id>@<scope>`，如 `capability:host.metrics.read@all`（映射 `host.metrics.snapshot/range`）、`capability:containers.read@host:<id>`；完整映射由 `CapabilityCatalog` 维护 |
| 单控制面信任根 | control-plane trust root | 多机模型下 server 持有 CA/主密钥/所有主机连接与权限；完全失陷时可对已注册主机执行白名单 root 能力，此风险被明确接受并在安全模型中缓解/记录边界 |
| 面板服务端 | `rspanel-server` / server | 非特权进程，提供 Web SPA、REST API、SSE/WS 入口、认证/RBAC、业务编排、Job、元数据库、告警与插件宿主 |
| 特权代理 | `rspanel-agent` / agent | root 进程，执行受控宿主系统读写与采集；本地模式仅经 UDS（`SO_PEERCRED`），远程模式（M7+）不监听入站端口、仅主动出站 mTLS 连接 Agent Gateway；维护操作日志与 SSH 待确认事务 |
| 管理 CLI | `rspanel-ctl` | 本机管理命令：生成 setup token、重置管理员、导出 OpenAPI、诊断等 |
| 控制面 | control plane | 指 server 侧（鉴权、编排、状态、审计）；执行面为 agent |
| 元数据库 | metadata database | 保存用户、权限、会话、设置、审计、Job、告警、站点/数据库/应用登记、插件授权的数据库，默认 SQLite，可切换 PG/MySQL |
| 主密钥 | master key | `/var/lib/rspanel/server/master.key`（32 字节）；用于信封加密 secrets |
| 信封加密 | envelope encryption | 每条秘密用随机 nonce + XChaCha20-Poly1305 加密，绑定 AAD 与 key_version |
| 能力 | capability / Agent capability | Agent 注册的命名空间方法（如 `host.metrics.snapshot`、`sites.apply`），有参数 schema 与错误码 |
| 能力探测 | capability discovery | server 启动/重连时通过 `/health/v1` 获取宿主机支持的功能，用于 UI 引导与禁用 |
| UDS | Unix Domain Socket | Server↔Agent 本地通信通道 `/run/rspanel/agent.sock`（0660 root:rspanel） |
| 对端凭据 | `SO_PEERCRED` | Linux 套接字对端 UID/GID/PID 信息；Agent 用它确认调用方为 `rspanel` 用户 |
| 会话 | session | 浏览器登录后的服务端会话（HttpOnly Cookie + DB 中 token 哈希），带空闲/绝对超时 |
| CSRF Token | CSRF token | 与会话绑定的请求头凭证 `X-Rspanel-CSRF`，用于 Cookie 认证的非安全方法 |
| API Token | API Token | 面向自动化的 bearer token（`rsp_<id>_<secret>`），带 scope 与过期时间，仅存哈希 |
| RBAC | Role-Based Access Control | 用户-角色-权限模型；权限为 `resource:action` 字符串（如 `sites:manage`） |
| 内置角色 | built-in role | `super_admin`、`operator`、`viewer` |
| Setup Token | setup token | 首次初始化一次性凭证，由本机 root 通过 `rspanel-ctl setup-token` 生成，24h 过期 |
| TOTP | Time-based One-Time Password | 二次验证动态码（RFC 6238）；secret 加密存储，恢复码哈希存储 |
| 审计日志 | audit log | 追加写操作记录，含 actor、动作、资源、结果、来源 IP、request_id、脱敏详情 |
| 问题详情 | Problem Details | RFC 9457 标准错误响应（`application/problem+json`），含稳定 `code` 与 `request_id` |
| 请求 ID | `request_id` | 贯穿浏览器请求、审计、日志与 Agent 调用的追踪 ID |
| 幂等键 | `Idempotency-Key` | 变更 POST 可选头，24 小时内重放返回首次结果/Job |
| Job | job / 任务 | 异步长任务实体（`queued/running/cancelling/succeeded/failed/cancelled`），带进度、日志、终态与审计 |
| 事件总线 | EventBus | server 进程内事件分发（tokio broadcast）；SSE 按权限过滤后推送浏览器 |
| SSE | Server-Sent Events | 浏览器 `/api/v1/events` 与 Agent `/events/v1` 的单向事件流；心跳与短时重放 |
| WebSocket | WS | 终端双向字节流（浏览器 `/api/v1/ws/terminal/{id}`，Agent `/ws/v1/terminal/{stream_id}`） |
| 终端会话 | terminal session / PTY | Agent 中由 `forkpty` 创建的伪终端会话；WS 传原始字节，JSON 控制帧传 resize/exit |
| 能力路径模型 | capability-based path safety | 使用 `openat2`/`cap-std`/逐段 `O_NOFOLLOW` 等避免路径穿越与符号链接逃逸 |
| 受管目录 | managed directory | RsPanel 明确管理的宿主路径：站点 include、证书目录、应用 stack 目录等 |
| 期望状态/观察状态 | desired state / observed state | 数据库中期望配置版本/哈希 vs Agent 实际应用并确认的版本/哈希 |
| 配置漂移 | drift | observed 与 desired 不一致的状态（`drifted`），需重新应用或修复 |
| 控制面就绪 | `/readyz` | 仅表示控制面就绪（配置/数据库迁移/事件总线/调度器/插件/Gateway 配置），不要求任何 Agent 在线；主机健康单独查询 |
| 应用模板 | app template | 声明式应用定义（manifest + compose 模板 + 变量 schema），用于应用商店一键部署 |
| Stack | compose stack | 由 Compose 项目管理的容器集合；项目名 `rp_<stack_id>`，受管目录 `/opt/rspanel/stacks/<id>/` |
| 安全应用模式 | validate/backup/apply/verify/rollback | 宿主配置变更的统一安全流程（Nginx/sshd/防火墙等） |
| 插件 | plugin | WASM Component Model 扩展，运行在 server 的 wasmtime 沙箱中，通过 host ABI 使用受限能力 |
| Host ABI | host ABI | 插件可调用的宿主导入接口集合（kv/log/http/notify/capability）与导出接口（init/handle/on-event） |
| Manifest | `manifest.yaml` | 插件/应用模板的元数据与权限/变量声明文件 |
| 插件包 | `.rspanel-plugin` | 插件归档（manifest + wasm 组件 + 可选 ui/资源 + 签名字段） |
| 告警规则 | alert rule | 指标阈值/事件/证书到期/Agent 离线等条件，带冷却时间与通知通道 |
| 告警事件 | alert event | 规则触发后的活跃/确认/恢复状态实体，按 fingerprint 去重 |
| 通知通道 | alert channel | SMTP 或 Webhook 通道；凭据加密存储并记录投递结果 |
| 安全基线 | security baseline | 对 SSH、防火墙、更新、账号等检查项集合，给出通过/风险与建议 |
| 回环部署 | loopback deployment | 默认监听 `127.0.0.1:7080`，通过反向代理提供 HTTPS 的推荐部署方式 |
| 文档驱动开发 | documentation-driven development | 先评审需求/架构/ADR/契约，再实现，验收后更新 features/roadmap/CHANGELOG 的流程 |
| 归档 | `docs/archive/` | 只读的历史验收与检视摘要，不作为当前事实源 |
