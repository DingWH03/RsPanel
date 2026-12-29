# rspanel 术语表

| 术语 | 英文/标识符 | 说明 |
|------|-------------|------|
| 面板服务端 | `rspanel-server` / server | 非特权进程，提供 Web SPA、REST API、SSE/WS 入口、认证/RBAC、业务编排、Job、元数据库、告警与插件宿主 |
| 特权代理 | `rspanel-agent` / agent | root 进程，仅通过 Unix Domain Socket 暴露受控能力，执行宿主系统读写与采集 |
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
| 受管目录 | managed directory | rspanel 明确管理的宿主路径：站点 include、证书目录、应用 stack 目录等 |
| 期望状态/观察状态 | desired state / observed state | 数据库中期望配置版本/哈希 vs Agent 实际应用并确认的版本/哈希 |
| 配置漂移 | drift | observed 与 desired 不一致的状态（`drifted`），需重新应用或修复 |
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
