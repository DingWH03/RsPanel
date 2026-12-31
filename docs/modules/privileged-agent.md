# 特权 Agent 模块（rspanel-agent / rspanel-agent-client）

> 实现状态（v0.1.0 未发布）：已实现 UDS 服务、SO_PEERCRED 校验、JSON-RPC 能力分发、操作记录、指标采样历史与终端流式帧桥接；pkg 安装/移除与 plugin 宿主未启用，多机出站 mTLS 网关待 M7。

## 1. 职责与边界

- **rspanel-agent（root）**：本地模式通过 Unix Domain Socket、远程模式（M7+）通过主动出站 mTLS WSS 连接 Agent Gateway 提供受控能力服务；组合系统领域模块（host/fs/terminal/pkg/sites/database/container/security）执行宿主读写；采集并推送指标/事件；确保每个操作有参数校验、路径/目标约束、操作围栏（`operation_id`/`fencing_token`）、超时与日志脱敏；维护最小操作日志与 SSH 待确认事务。
- **rspanel-agent-client（server 侧库）**：`AgentTransport` 抽象（`UnixSocketTransport` / `GatewayTransport`）、`AgentRegistry`（按 `host_id` 路由、能力/协议版本缓存、健康状态）、连接池/重连/超时/错误映射。
- **不负责**：用户鉴权/RBAC、业务数据持久化、前端逻辑、告警评估、插件运行。Agent 不信任“调用者声称的权限”，只依赖 UDS 对端凭据 + 方法/参数本地校验。

## 2. 运行模型

- systemd 单元 `rspanel-agent.service`：`Type=simple`、`User=root`、`Restart=on-failure`、`RestartSec=3`；`/run/rspanel` 由 packaging 的 tmpfiles 创建为 `0750 root:rspanel`（**不要**依赖 systemd `RuntimeDirectory` 默认创建 `root:root` 导致 server 无法访问 socket）。
- 配置 `/etc/rspanel/agent.toml`（root:root 0600；字段见 [core-contracts.md](core-contracts.md) §2.4 与 [config/agent.toml.example](../../config/agent.toml.example)）；未知字段拒绝，加载失败退出并输出明确错误到 journald。
- 监听流程：
  1. 启动日志与配置校验；
  2. 探测宿主能力（`/etc/os-release`、包管理器、systemd、Web 服务器、Docker、防火墙后端、SSH 配置目录、文件系统能力如 `openat2`）；
  3. **启动恢复**：扫描 `/var/lib/rspanel/agent/pending/` 待确认事务（已过期→立即回滚，未过期→恢复定时器）与 `/var/lib/rspanel/agent/operations/` 未完成操作日志（保留用于 Server 重连对账/崩溃恢复）；
  4. 本地模式创建/清理 socket（若已存在且非本进程持有，先探测 `/health/v1`，存活则拒绝启动避免双实例）；目录 `0750`、socket `0660`（owner root:rspanel）；远程模式（`[remote].enabled=true`）不创建 socket 监听，仅初始化出站 mTLS 客户端（证书/私钥/CA 文件校验 0600）；
  5. 注册能力方法表（编译期静态映射 + 运行时能力标记）；
  6. 启动后台任务：指标采集采样器、事件广播、过期会话回收、心跳；
  7. 本地服务 UDS HTTP `/health/v1`、`/rpc/v1`、`/events/v1`、`/ws/v1/terminal/{id}`、`/files/v1/content`；远程经 Gateway 多路复用帧承载同一语义（Agent **不监听任何入站 TCP 端口**）；
  8. 收到 SIGTERM 优雅关闭：停止接收、关闭 PTY 子进程组、刷写操作日志/待确认事务状态、移除 socket（本地）。

## 3. 连接认证与请求校验

- 接受连接后读取 `SO_PEERCRED`：校验 UID 等于配置的 `allowed_uid`（默认解析系统用户 `rspanel` 的 UID）；不匹配立即关闭连接并记录警告（限频，避免日志风暴）。
- 不暴露网络端口；机器上其他普通用户无法连接（目录/套接字权限 + UID 校验双保险）。
- **远程模式（M7+）**：Agent 主动出站连接 `wss://<gateway>:7443/agent/v1/connect`（TLS 1.3 + mTLS，证书 SAN=`urn:rspanel:host:<host_id>`）；请求 `meta.host_id` 必须与证书身份一致，否则返回 `host_mismatch`；Gateway 详见 [multi-host.md](../multi-host.md) §4。Agent 仍不监听任何入站端口。
- 每次 RPC：
  1. 解析 JSON-RPC 2.0 信封，校验 `jsonrpc`/`id`/`method`/`params` 类型；
  2. 方法白名单查找（静态表）；未知方法 `-32601`；
  3. 使用 `serde` + 自定义校验器校验参数（范围/枚举/路径/标识符格式）；
  4. 生成 `OperationContext { request_id, actor, job_id, method }` 用于日志与审计日志（Agent 端仅结构化日志，不写业务审计）；
  5. 执行（可能涉及阻塞线程池/子进程/流）；变更操作校验 `operation_id`/`fencing_token`：写入操作日志 `operations/<operation_id>.json`（root 0600，状态 started），拒绝旧令牌（`stale_operation`），完成写 succeeded/failed；返回结果或标准化错误。
- `meta` 仅用于日志与排障；即使缺失/伪造也不影响安全校验（安全来自 server 鉴权 + Agent 本地规则）。长度/字段数量限制防滥用。

## 4. 能力注册与模块组合

| 模块 crate | 方法命名空间 | 关键依赖/适配 |
|------------|--------------|---------------|
| `rspanel-host` | `host.*` | `/proc`、`/sys`、systemd（`systemctl` / D-Bus 可选）、`nix`/`procfs` |
| `rspanel-terminal` | `terminal.*` + WS | `portable-pty`/`nix::pty`、`nix::unistd`、tokio |
| `rspanel-fs` | `files.*` + 文件流 | Linux `openat2`（`RESOLVE_IN_ROOT|RESOLVE_NO_MAGICLINKS`，旧内核回退 `O_NOFOLLOW`）+ 父目录 fd 相对操作、tar/flate2/zstd 等归档库 |
| `rspanel-pkg` | `pkg.*`（供其他模块内部复用） | apt/dpkg、dnf/rpm、pacman（命令参数数组 + 非交互环境） |
| `rspanel-sites` | `sites.*` | 包管理（安装 OpenResty/Nginx）、配置渲染、`nginx -t`、reload、ACME |
| `rspanel-database` | `databases.*` | 包管理、systemd、MySQL/PostgreSQL/Redis 客户端/初始化命令、TCP 连通性 |
| `rspanel-container` | `containers.*` | Docker socket（bollard）、`docker compose` CLI、Compose 模板渲染 |
| `rspanel-security` | `security.*` | ufw/firewalld CLI 或配置文件、sshd 配置片段（持久化确认事务）、fail2ban、基线检查 |
| 内建运维 | `operations.*` | `operations.status`、`operations.list`（操作日志对账；不暴露业务数据） |
| 日志中心（N1） | `logs.*` | 固定磁盘面板日志/归档、journald unit 日志、站点固定日志、`docker logs`/`compose logs`；严格路径/unit/容器参数校验与输出上限，见 [logging.md](logging.md) |

- 能力方法表集中注册于 `rspanel-agent/src/capabilities.rs`（或各模块导出 `Capability` 描述），`/health/v1` 汇总返回。新增方法必须：在 `rspanel-proto` 定义参数/结果类型、在模块文档登记、在契约测试添加样例。

## 5. 子进程与外部命令规范

- 统一封装 `CommandRunner`：`program` 绝对路径或经 `PATH` 白名单解析（避免被环境劫持，Agent 使用受控 `PATH`）；参数数组传入（禁止 shell 字符串拼接）；设置 `env_clear` + 必要环境白名单、工作目录、超时、输出上限、kill-on-drop；捕获 stdout/stderr 并脱敏日志。
- 外部命令输出解析优先结构化格式（`--porcelain`/`-o json`/`--json`）；无法结构化时使用严格正则/状态解析并有版本探测。
- 交互式/长任务通过流式事件报告进度/日志，不把大输出读入内存；同时更新 Job 上下文供 server 记录。
- 包管理/数据库命令使用非交互环境（`DEBIAN_FRONTEND=noninteractive` 等），禁止隐式提示阻塞。

## 6. 事件广播（`GET /events/v1`）

- Agent 内 `EventHub`（tokio broadcast）汇聚：指标采样、Job 步骤日志/进度、服务/资源状态、SSH 确认窗口截止事件；宿主相关事件 `payload` 含 `host_id`；本地经 `GET /events/v1` SSE 输出，远程经 Gateway `EVENT_SUBSCRIBE/EVENT` 帧输出。
- SSE 处理：解析 `topics`、建立有界队列、心跳 15s；断开清理；慢消费者丢弃可合并事件（指标/日志）并发送 `overflow` 事件或断开；事件不持久化，server 通过 RPC/DB 兜底。
- 重连：server 检测 `/health/v1`（`boot_id` 变化说明 Agent 重启）→ 重建订阅、使缓存失效、刷新能力、标记进行中的 Job 失败（或按恢复逻辑处理）。

## 7. 终端与文件流

- 终端：`terminal.open` 创建 PTY 会话并返回 `stream_id`；`/ws/v1/terminal/{stream_id}` 校验 `stream_id` 存在（同一 UDS 对端）；二进制帧透传、JSON 控制帧处理 `resize/close/exit/error/ping`；会话上限/超时/输出缓冲；关闭时回收进程组（`SIGHUP` → 超时 `SIGKILL`）。
- 文件流：`/files/v1/content` 流式 GET/PUT，路径经 `rspanel-fs` 校验；写临时文件后原子替换；校验 `Content-Length` 与配额；流期间可取消并清理临时文件。

## 8. 生命周期与恢复

- 崩溃退出由 systemd 重启；启动时清理遗留 PTY 进程/临时文件（仅清理本进程创建且过期的），同时加载 `operations/` 与 `pending/` 恢复状态；不持久化业务业务数据。
- `/health/v1`/`HELLO` 返回 `protocol`、`protocol_version`（semver）、`agent_version`、`build`、`host_id`、`os`/`arch`、`min_server_version`/`max_server_version`、宿主与 `methods` 能力；Server 按 [multi-host.md](../multi-host.md) §4.2/§10 做兼容矩阵与滚动升级（Agent-only 包、排空、重启、健康检查、失败回滚）。
- SSH 等待确认事务持久化在 `/var/lib/rspanel/agent/pending/<operation_id>.json`（root 0600：旧/新配置备份、新配置哈希、截止时间、确认 token 哈希、host_id/operation_id）；Agent 重启/崩溃后仍执行自动回滚；确认需一次性 token + 当前配置哈希匹配。
- 日志：`tracing` 输出到 stderr/journald；N1 起同时按固定路径写入 `/var/log/rspanel/agent/agent.log`（JSON 行，轮转并 gzip 归档到 `archive/`；见 [logging.md](logging.md)），包含 request_id/method/耗时/结果，参数日志默认只记录摘要并脱敏；原始服务/容器日志不写入 SQL。

## 9. 安全与验收要点

- UDS 权限测试：非 `rspanel` UID 连接被拒；`/run/rspanel` 由 tmpfiles 为 0750 root:rspanel、socket 为 0660。
- 远程模式：证书 SAN/host_id 校验、未授权/吊销证书拒绝、`meta.host_id` 不一致 `host_mismatch`、Gateway 帧/流控限制、旧 `fencing_token` 拒绝 `stale_operation`、操作日志崩溃恢复与对账；Agent 无入站 TCP 监听验证（`ss -lntp` 无 rspanel-agent）。
- SSH 待确认事务在 `kill -9`/重启于确认窗口内仍自动回滚（未过期恢复定时器、过期立即回滚）；确认 token 重放/配置哈希不匹配拒绝。
- 未知方法、越权路径、非法参数、路径穿越/符号链接、超长输出、超时子进程、并发上限测试。
- 命令注入测试：文件名/参数包含 `;`、`$()`、换行、`--` 开头等不会被执行/误解析。
- 能力发现/版本协商/重连/Agent 重启恢复测试。
- 无通用 shell/exec 方法暴露；新增 RPC 方法评审检查是否引入任意命令/路径写入能力。

> 补充（v0.1.0）：Agent 暴露 `components.status` 与 `components.install`，仅接受白名单组件（`nginx`/`docker`），由 `rspanel-pkg` 映射发行版包并调用包管理器；长耗时安装由 Server 以 Job + 延长超时调用，Agent 记录操作日志。任意包名安装（`pkg.install`）仍禁用。
