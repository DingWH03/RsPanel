# 特权 Agent 模块（rspanel-agent / rspanel-agent-client）

## 1. 职责与边界

- **rspanel-agent（root）**：通过 Unix Domain Socket 提供受控能力服务；组合系统领域模块（host/fs/terminal/pkg/sites/database/container/security）执行宿主读写；采集并推送指标/事件；确保每个操作有参数校验、路径/目标约束、超时与审计上下文日志。
- **rspanel-agent-client（server 侧库）**：UDS HTTP 客户端（RPC/SSE/WS/文件流）、连接池、重连、超时、错误映射、能力缓存、`AgentTransport` 抽象。
- **不负责**：用户鉴权/RBAC、业务数据持久化、前端逻辑、告警评估、插件运行。Agent 不信任“调用者声称的权限”，只依赖 UDS 对端凭据 + 方法/参数本地校验。

## 2. 运行模型

- systemd 单元 `rspanel-agent.service`：`Type=simple`、`User=root`、`Restart=on-failure`、`RestartSec=3`；启动前确保 `/run/rspanel` 存在（tmpfiles/systemd RuntimeDirectory 由 packaging 配置）。
- 配置 `/etc/rspanel/agent.toml`（结构见 [core-contracts.md](core-contracts.md) §2.4）；未知字段拒绝，加载失败退出并输出明确错误到 journald。
- 监听流程：
  1. 启动日志与配置校验；
  2. 探测宿主能力（`/etc/os-release`、包管理器、systemd、Web 服务器、Docker、防火墙后端、SSH 配置目录、文件系统能力如 `openat2`）；
  3. 创建/清理 socket 路径（若已存在且非本进程持有，先检测是否已被其他 Agent 占用：尝试连接 `/health/v1`，存活则拒绝启动，避免双实例）；设置目录 `0750`、socket `0660`（owner root:rspanel 组）；
  4. 注册能力方法表（编译期静态映射 + 运行时能力标记）；
  5. 启动后台任务：指标采集采样器、事件广播、过期会话回收；
  6. 服务 UDS HTTP `/health/v1`、`/rpc/v1`、`/events/v1`、`/ws/v1/terminal/{id}`、`/files/v1/content`；
  7. 收到 SIGTERM 优雅关闭：停止接收、关闭 PTY 子进程组、刷新状态、移除 socket。

## 3. 连接认证与请求校验

- 接受连接后读取 `SO_PEERCRED`：校验 UID 等于配置的 `allowed_uid`（默认解析系统用户 `rspanel` 的 UID）；不匹配立即关闭连接并记录警告（限频，避免日志风暴）。
- 不暴露网络端口；机器上其他普通用户无法连接（目录/套接字权限 + UID 校验双保险）。
- 每次 RPC：
  1. 解析 JSON-RPC 2.0 信封，校验 `jsonrpc`/`id`/`method`/`params` 类型；
  2. 方法白名单查找（静态表）；未知方法 `-32601`；
  3. 使用 `serde` + 自定义校验器校验参数（范围/枚举/路径/标识符格式）；
  4. 生成 `OperationContext { request_id, actor, job_id, method }` 用于日志与审计日志（Agent 端仅结构化日志，不写业务审计）；
  5. 执行（可能涉及阻塞线程池/子进程/流），返回结果或标准化错误。
- `meta` 仅用于日志与排障；即使缺失/伪造也不影响安全校验（安全来自 server 鉴权 + Agent 本地规则）。长度/字段数量限制防滥用。

## 4. 能力注册与模块组合

| 模块 crate | 方法命名空间 | 关键依赖/适配 |
|------------|--------------|---------------|
| `rspanel-host` | `host.*` | `/proc`、`/sys`、systemd（`systemctl` / D-Bus 可选）、`nix`/`procfs` |
| `rspanel-terminal` | `terminal.*` + WS | `portable-pty`/`nix::pty`、`nix::unistd`、tokio |
| `rspanel-fs` | `files.*` + 文件流 | `cap-std`/`rustix`（`openat2` 可用时使用）、tar/flate2/zstd 等归档库 |
| `rspanel-pkg` | `pkg.*`（供其他模块内部复用） | apt/dpkg、dnf/rpm、pacman（命令参数数组 + 非交互环境） |
| `rspanel-sites` | `sites.*` | 包管理（安装 OpenResty/Nginx）、配置渲染、`nginx -t`、reload、ACME |
| `rspanel-database` | `databases.*` | 包管理、systemd、MySQL/PostgreSQL/Redis 客户端/初始化命令、TCP 连通性 |
| `rspanel-container` | `containers.*` | Docker socket（bollard）、`docker compose` CLI、Compose 模板渲染 |
| `rspanel-security` | `security.*` | ufw/firewalld CLI 或配置文件、sshd 配置片段、fail2ban、基线检查 |

- 能力方法表集中注册于 `rspanel-agent/src/capabilities.rs`（或各模块导出 `Capability` 描述），`/health/v1` 汇总返回。新增方法必须：在 `rspanel-proto` 定义参数/结果类型、在模块文档登记、在契约测试添加样例。

## 5. 子进程与外部命令规范

- 统一封装 `CommandRunner`：`program` 绝对路径或经 `PATH` 白名单解析（避免被环境劫持，Agent 使用受控 `PATH`）；参数数组传入（禁止 shell 字符串拼接）；设置 `env_clear` + 必要环境白名单、工作目录、超时、输出上限、kill-on-drop；捕获 stdout/stderr 并脱敏日志。
- 外部命令输出解析优先结构化格式（`--porcelain`/`-o json`/`--json`）；无法结构化时使用严格正则/状态解析并有版本探测。
- 交互式/长任务通过流式事件报告进度/日志，不把大输出读入内存；同时更新 Job 上下文供 server 记录。
- 包管理/数据库命令使用非交互环境（`DEBIAN_FRONTEND=noninteractive` 等），禁止隐式提示阻塞。

## 6. 事件广播（`GET /events/v1`）

- Agent 内 `EventHub`（tokio broadcast）汇聚：指标采样（按订阅者合批）、Job 步骤日志/进度（由执行模块通过 `OperationContext` 发布）、服务/资源状态变化。
- SSE 处理：解析 `topics`、建立有界队列、心跳 15s；断开清理；慢消费者丢弃可合并事件（指标/日志）并发送 `overflow` 事件或断开；事件不持久化，server 通过 RPC/DB 兜底。
- 重连：server 检测 `/health/v1`（`boot_id` 变化说明 Agent 重启）→ 重建订阅、使缓存失效、刷新能力、标记进行中的 Job 失败（或按恢复逻辑处理）。

## 7. 终端与文件流

- 终端：`terminal.open` 创建 PTY 会话并返回 `stream_id`；`/ws/v1/terminal/{stream_id}` 校验 `stream_id` 存在（同一 UDS 对端）；二进制帧透传、JSON 控制帧处理 `resize/close/exit/error/ping`；会话上限/超时/输出缓冲；关闭时回收进程组（`SIGHUP` → 超时 `SIGKILL`）。
- 文件流：`/files/v1/content` 流式 GET/PUT，路径经 `rspanel-fs` 校验；写临时文件后原子替换；校验 `Content-Length` 与配额；流期间可取消并清理临时文件。

## 8. 生命周期与恢复

- 崩溃退出由 systemd 重启；启动时清理遗留 PTY 进程/临时文件（按命名空间/标记文件；谨慎仅清理本进程创建且过期的）；不持久化业务状态。
- 与 server 版本不匹配：`/health/v1` 协议主版本不一致时 server 拒绝调用并提示重新安装；同包升级后同步重启两服务（packaging 的 post-transaction 处理或文档要求）。
- 日志：`tracing` 输出到 stderr/journald；包含 request_id/method/耗时/结果，参数日志默认只记录摘要并脱敏。

## 9. 安全与验收要点

- UDS 权限测试：非 `rspanel` UID 连接被拒；socket/目录权限符合 0660/0750。
- 未知方法、越权路径、非法参数、路径穿越/符号链接、超长输出、超时子进程、并发上限测试。
- 命令注入测试：文件名/参数包含 `;`、`$()`、换行、`--` 开头等不会被执行/误解析。
- 能力发现/版本协商/重连/Agent 重启恢复测试。
- 无通用 shell/exec 方法暴露；新增 RPC 方法评审检查是否引入任意命令/路径写入能力。
