# 日志中心与日志归档模块（logging）

> 实现状态：**N1 / ISSUE-033 核心、N2 / ISSUE-036 增强与 N3-4 Compose Stack 日志已实现并通过本地 Debian arm64 验收**。已落地：固定路径 JSON 行日志/轮转/gzip/清理、日志中心 API 与 `/logs` 页面、`logs:read`/`logs:manage`、`access_events` 面板/SSH 事件采集、SSH 活跃会话、SSE 实时日志流（面板增量游标/服务站点容器增量去重）、`site_logs` 清理联动、7 天失败统计图，以及 Compose 栈日志 Tab/`GET /api/v1/app-stacks/{id}/logs`（Agent `containers.stacks.logs`，按栈/服务/关键字/tail 查询，暂不支持 SSE 跟随）。

## 1. 职责与边界

- **统一日志查看**：面板自身日志（server/agent/ctl）、systemd 服务日志、站点访问/错误日志、容器/Compose 日志的尾部查看、过滤、下载与实时跟随；提供统一日志中心页面。
- **固定位置持久化**：面板日志固定写入 `/var/log/rspanel/` 下的磁盘文件，按大小/日期轮转并压缩归档；站点日志固定写入 `/var/log/nginx/` 受管文件并由 logrotate 轮转压缩；容器日志继续由 Docker `json-file` 驱动写入固定目录并限制大小。
- **少量 SQL 日志**：元数据库只保留审计记录、Job 状态与有限 Job 日志、告警事件等少量结构化操作记录；**不把服务/站点/容器/系统原始日志写入 SQLite 或 PostgreSQL/MySQL**。
- **不负责**：替代 journald 或 Docker 日志驱动；不内嵌 ELK/Loki/全文检索引擎；不做跨主机日志集中存储（多机 M7+ 仍由 Server 按 `host_id` 经 Agent 按需查询各主机本机日志）；不做日志转发到外部系统（后续可插件化）。
- **相关模块**：审计记录与保留见 [audit-alerts.md](audit-alerts.md)；Job 日志见 [server-api.md](server-api.md)；服务/站点/容器各自日志来源见 [host-monitoring.md](host-monitoring.md)、[sites-proxy.md](sites-proxy.md)、[containers-apps.md](containers-apps.md)；Agent 能力边界见 [privileged-agent.md](privileged-agent.md)。

## 2. 固定磁盘路径与日志归属

| 日志类型 | 固定路径 | 写入方 / 权限 | 轮转、压缩与保留 |
|----------|----------|---------------|------------------|
| 面板 server 日志 | `/var/log/rspanel/server/server.log`；归档 `/var/log/rspanel/server/archive/server-<UTC时间戳>.log.gz` | `rspanel-server`（`rspanel:rspanel`，目录 0750，文件 0640） | 进程内轮转：单文件达到 20 MiB 或每日 00:00 UTC 切换；关闭后的文件 gzip 压缩移入 `archive/`；默认保留 30 天且归档总量上限 512 MiB，超限从最旧开始删除 |
| 面板 agent 日志 | `/var/log/rspanel/agent/agent.log`；归档 `/var/log/rspanel/agent/archive/agent-<UTC时间戳>.log.gz` | `rspanel-agent`（目录 `root:rspanel` 0750，文件 root 0640；由 Agent 经日志 API 读取） | 同 server（默认 20 MiB / 每日、gzip、30 天 / 512 MiB） |
| 面板 CLI 操作日志 | `/var/log/rspanel/ctl/ctl.log`；归档 `/var/log/rspanel/ctl/archive/ctl-<UTC时间戳>.log.gz` | `rspanel-ctl` 以 root 执行时追加（目录 `root:rspanel` 0750，文件 root 0640）；同时写一条 `audit_logs` 操作记录 | 默认 30 天且归档总量上限 128 MiB；`setup-token`、`reset-admin` 等不得记录明文 token/密码 |
| systemd 服务/系统日志 | journald 持久路径 `/var/log/journal/<machine-id>/`（未启用持久化时 `/run/log/journal/`） | systemd-journald（发行版管理） | 由 journald 原生轮转/压缩；面板不复制、不改写全局 `journald.conf`，仅经 `journalctl` 参数化查询；可选在“系统工具箱”中执行需确认的 vacuum |
| 站点访问/错误日志 | `/var/log/nginx/rspanel-<site>-access.log`、`/var/log/nginx/rspanel-<site>-error.log`（OpenResty 使用其对应日志目录，由 Agent 探测） | Nginx/OpenResty worker（发行版默认属主）；Agent 创建受管配置时写入 `access_log`/`error_log` 指令 | 由 Agent 写入 `/etc/logrotate.d/rspanel-nginx`：`daily`、`rotate 14`、`compress`、`delaycompress`、`notifempty`、`missingok`；站点删除时保留日志文件（由管理员或清理工具处理） |
| 容器日志 | Docker 默认 `/var/lib/docker/containers/<container-id>/<container-id>-json.log` | Docker daemon（`json-file` 驱动） | 由 Docker 按 `/etc/docker/daemon.json` 轮转；`components.install` 首次安装 Docker 时默认写入 `max-size=10m`、`max-file=3`；已有配置保留，不覆盖 |
| Compose Stack 日志 | 同上（各容器独立文件）；查询经 `docker compose logs` | Docker / Compose | 同容器日志 |
| 数据库等 systemd 服务日志 | 通过 journald 按 unit 查询（如 `mariadb.service`、`postgresql.service`、`redis-server.service`）；发行版自带的文件日志保持原路径不迁移 | 发行版服务 | 由 journald / 发行版 logrotate 管理 |
| 审计/Job 等少量 SQL 日志 | 元数据库 `audit_logs`、`job_logs`、`job` 表；Agent 最小操作状态 `/var/lib/rspanel/agent/operations/*.json` | server / agent | 见 §3 |

- `/var/log/rspanel/` 目录由 packaging 的 tmpfiles 创建：`d /var/log/rspanel 0750 root rspanel -`、`d /var/log/rspanel/server 0750 rspanel rspanel -`、`d /var/log/rspanel/agent 0750 root rspanel -`、`d /var/log/rspanel/ctl 0750 root rspanel -`；归档子目录由写入方创建并保持 0750。
- 日志固定根目录之外不提供任意路径读取；站点/服务日志路径仅按已登记的站点 ID 与 unit 名解析。

## 3. SQL 中保留的最小日志

元数据库只保存少量结构化操作/审计数据，均带保留策略与清理 Job：

| 数据 | 表/位置 | 内容 | 默认保留 |
|------|---------|------|----------|
| 操作/安全审计 | `audit_logs` | 认证、变更、敏感读取、日志下载/清理、`rspanel-ctl` 管理操作摘要（脱敏） | 180 天（可配置，最小 7 天；清理 Job 分批删除） |
| Job 日志 | `job_logs` | 每次任务最近日志行（单 Job 上限 2 MiB / 5000 行，超出截断并标注） | 14 天（可配置） |
| Job 状态/结果 | `jobs` | 状态、进度、结果与错误摘要（不含完整原始输出） | 30 天（可配置） |
| 告警事件/投递 | `alert_events`、`alert_deliveries` | 事件摘要与投递结果，不含通知凭据 | 180 天（可配置） |
| Agent 操作恢复日志 | `/var/lib/rspanel/agent/operations/<operation_id>.json` | 最小围栏/对账状态，不是业务日志 | 有限保留（操作对账窗口后清理） |
| 登录与连接监视事件 | `access_events` | 面板登录/登出/初始化/失败、SSH 登录成功/失败（用户名、来源 IP/端口、结果、会话引用、脱敏 detail）；SSH 事件由 Server 批量轮询 Agent 解析 journald 后去重写入；不保存密码/密钥 | 90 天（配置 `retention.access_event_days`；分批删除） |

- 原始 systemd/站点/容器日志不写入 SQL；Job 大输出通过 Agent 日志中心的固定文件或 journald 查看，SQL 仅保留截断后的摘要行。
- 清理任务作为后台 Job 按天分批执行，避免长事务与 SQLite 写锁竞争；清理前后写审计 `system.job_prune` / `system.audit_prune` / `logs.cleanup`。

## 4. 轮转、压缩与归档实现要求

- **进程内轮转**：`rspanel-server` 与 `rspanel-agent` 使用带滚动文件 appender 的 `tracing-subscriber`（如 `tracing-appender`）或等价实现，启动时输出到 stderr/journald 与固定文件；写文件失败时降级为仅 stderr，不影响服务可用性。
- **格式**：每行一条 JSON（JSON Lines），至少包含 `ts`、`level`、`target`、`message`；请求上下文尽量带 `request_id`、`host_id`、`method`、`path`、`status`、`latency_ms`、`job_id`、`actor` 摘要；日志字段白名单/统一脱敏（`password`、`token`、`secret`、`private_key`、`authorization`、`cookie` 替换为 `[REDACTED]`）。
- **压缩归档**：关闭的日志文件以 gzip（`.gz`）压缩后移入同级 `archive/`，文件名包含 UTC 时间戳；使用临时文件 + 原子 rename，避免半写归档；归档保留按天数与总量双限制从最旧删除。
- **站点日志**：Agent 在渲染受管站点配置时写入固定 `access_log`/`error_log` 路径，并维护 `/etc/logrotate.d/rspanel-nginx`；不覆盖用户自建站点日志配置。
- **不修改全局日志策略**：不自动改写 `/etc/systemd/journald.conf` 或发行版 nginx 主配置日志段；部署文档建议启用持久化 journal（`Storage=persistent`）并设置合理 `SystemMaxUse`，由管理员决定。

## 5. 权限与审计

在 `rspanel-core::permissions` 新增：

| 权限 | 说明 |
|------|------|
| `logs:read` | 查看/跟随/下载面板、服务、站点、容器日志及归档（按主机范围过滤） |
| `logs:manage` | 触发面板/站点日志归档清理、日志保留手工清理（需确认；不提供任意路径删除） |

- 内置角色：`operator` 授予 `logs:read`/`logs:manage`；`viewer` 授予 `logs:read`；`super_admin` 通过 `*` 拥有全部权限。
- 审计动作：`logs.download`、`logs.archive_download`、`logs.cleanup`、`logs.stream_open`（敏感日志流可按需审计）；站点日志查看可记 `sites.logs_view`（只读可选）。下载/导出的日志可能含敏感信息，必须记录操作者、主机、目标、过滤范围与结果。
- 日志内容按纯文本渲染（前端禁止 `dangerouslySetInnerHTML`），对终端控制字符做安全展示/转义；日志行长度与返回总量有上限（默认最多 2000 行 / 1 MiB，超出截断并标记）。

## 6. Agent RPC 与 Server API（N1 契约）

### 6.1 Agent RPC（命名空间 `logs.*`）

| 方法 | 参数要点 | 返回/说明 |
|------|----------|-----------|
| `logs.panel.query` | `{ source: "server"\|"agent"\|"ctl", lines?, level?, q? }` | 读取固定位置当前日志尾部（限制行数/字节、可选 level 与关键字过滤）；当前文件不进归档实时跟随 |
| `logs.panel.archives` | `{ source }` | 归档文件列表（名称、大小、mtime）；只返回固定目录内 `.log.gz` |
| `logs.panel.archive_download` | `{ source, name }` | 返回解压后限长内容（上限 10 MiB；名称必须是白名单 basename） |
| `logs.panel.prune` | `{ source, older_than_days?, max_bytes? }` | 按保留天数/总量清理固定归档目录（受控清理） |
| `logs.panel.follow` | `{ source, cursor?, lines? }` | 面板日志增量跟随：首次返回尾部并返回 `inode:offset` 游标；后续仅返回新增完整行，轮转/截断返回 `reset=true` 并从头读取 |
| `logs.site.prune` | `{ older_than_days? }` | 清理 Nginx/OpenResty 日志目录中已轮转的 `rspanel-*.log.*`（保留活动 `.log`，限制旧文件天数） |
| `logs.unit.query` | `{ unit, lines?, q? }` | journalctl 参数化查询（`-u <unit> -n <lines> --no-pager -o short-iso`；unit 白名单；输出上限） |
| `logs.site.query` | `{ site_name, kind: "access"\|"error", lines?, q? }` | 读 `/var/log/nginx/rspanel-<site>-*.log`（OpenResty 对应目录）固定路径尾部；路径由 Agent 解析，不接受任意路径 |
| `logs.container.query` | `{ id, tail?, timestamps?, q? }` | `docker logs` 参数化调用（容器 ID/名称白名单，输出上限） |
| `containers.stacks.logs` | `{ stack_id, service?, tail?, q? }` | `docker compose logs --no-color --tail N [service]`（栈 ID/服务名白名单，输出行数截断） |
| `security.ssh.events` | `{ since_ms? }` | 解析 journald `sshd` 认证成功/失败/断开（`ssh_logout`）事件，供 Server 批量写入 `access_events`；仅 root Agent 可调用 |
| `security.ssh.sessions` | `{}` | 解析 `who -u` 返回当前活跃 SSH 会话（用户/tty/来源 IP/登录时间/空闲/PID） |

- 后续增量：`logs.stack.query`（Compose logs，随 N3-4 补齐）；实时跟随由 Server SSE 流复用上述查询与 `logs.panel.follow` 实现。

- 所有 RPC 必须：严格校验参数、设置超时与输出字节/行数上限、流式读取避免把大文件读入内存、错误信息不包含敏感内容。
- 新增 `logs` 能力标记进入 `/health/v1` 能力清单与 `CapabilityCatalog`。

### 6.2 浏览器 API

| 方法与路径 | 权限 | 说明 |
|------------|------|------|
| `GET /api/v1/hosts/{host_id}/logs/panel?source=server\|agent\|ctl&lines=&level=&q=` | `logs:read` | 面板固定磁盘日志尾部查询 |
| `GET /api/v1/hosts/{host_id}/logs/panel/archives?source=` | `logs:read` | 列出归档 |
| `GET /api/v1/hosts/{host_id}/logs/panel/archives/{name}?source=` | `logs:read` | 下载归档（记审计 `logs.archive_download`） |
| `GET /api/v1/hosts/{host_id}/logs/units/{unit}?lines=&q=` | `logs:read` | systemd 服务日志查询 |
| `GET /api/v1/sites/{id}/logs?kind=access\|error&lines=&q=` | `logs:read` | 站点固定日志尾部 |
| `GET /api/v1/containers/{id}/logs?tail=&timestamps=&q=` | `logs:read` | 容器日志尾部（按容器所属 `host_id` 路由） |
| `GET /api/v1/app-stacks/{id}/logs?service=&tail=&q=` | `logs:read` | Compose 栈日志尾部（按栈所属 `host_id` 路由） |
| `GET /api/v1/hosts/{host_id}/access-events?limit=&kind=&username=` | `logs:read` | 查询 SQL `access_events`（面板登录/登出/初始化/失败、SSH 登录/失败，按时间倒序） |
| `GET /api/v1/hosts/{host_id}/access-events/stats?days=7` | `logs:read` | 最近 N 天（1–30）事件总量、失败次数、按类型计数与每日柱状统计 |
| `GET /api/v1/hosts/{host_id}/logs/stream?target=panel\|services\|sites\|containers&...` | `logs:read` | SSE 实时日志流：1 秒轮询增量，事件 payload `{host_id,target,lines}`；面板按游标增量，其余按尾部去重；慢连接/断开自然清理 |
| `POST /api/v1/hosts/{host_id}/logs/cleanup` | `logs:manage` | 受控清理（`{target: "panel_archive"\|"sql_retention"\|"site_logs", source?, older_than_days?, confirm: true}`）；同步返回清理摘要并写审计，清理对象仅限固定归档目录、SQL 表或已轮转站点日志 |
| 后续增量 | `logs:read` | Compose `app-stacks/{id}/logs` 随 N3-4 补齐 |

- 现有 `GET /api/v1/hosts/{host_id}/services/{unit}/logs` 保留兼容，内部复用日志模块 unit 查询；后续可文档标记为同义入口。
- 主机离线返回 `503 host_offline` + `host_id`；非本地主机经 M7+ Agent Gateway 转发。

## 7. 前端日志中心

- 新增路由 `/logs`（导航“日志中心”）；权限 `logs:read` 可见。页面分 Tab：
  - 面板日志：server / agent / ctl 切换、级别过滤、关键字、行数、归档列表与下载；
  - 服务日志：主机 unit 选择/搜索、时间范围、优先级、跟随开关；
  - 站点日志：站点选择、access/error、跟随；
  - 容器日志：容器选择、tail、timestamps；Docker 不可用时引导安装组件（复用 `components.install`）；
  - Compose 栈日志：栈选择、可选 service、关键字与 tail；应用页 Stack 行内也可直接查看日志；
  - 登录与连接（`access_events`）：面板登录/登出/初始化/失败与 SSH 登录成功/失败事件列表，可按类型/用户名过滤；数据来自 SQL 少量监视表，不保存密码/密钥；
  - 审计日志与任务日志：复用/链接已有审计与任务中心页面，不做重复实现。
- 交互：等宽字体、自动换行开关、复制、下载、暂停/继续跟随、滚动到底部按钮；虚拟滚动或仅保留最近 N 行 DOM；过滤参数变化重新请求；错误展示 Problem Details 与 `request_id`。
- 在服务、站点、容器、任务详情页提供“查看日志”跳转/抽屉入口。

## 8. 打包、配置与保留（已实现）

- `packaging/tmpfiles/rspanel.conf` 创建 `/var/log/rspanel` 及 `{server,agent,ctl}` 子目录（0750，对应属主）；deb/rpm/pacman 随包安装并在 postinst/安装脚本修正属主与权限，不预创建日志文件（首次写入创建）。
- 站点日志轮转配置由 Agent 在创建/更新站点时写入 `/etc/logrotate.d/rspanel-nginx`（每日、gzip、保留 14 份）；打包不直接管理用户 Nginx 日志。
- 已同步 `config/server.toml.example`、`config/agent.toml.example`、`rspanel-core::config` 与部署文档：
  - server `[logging]`：`dir = "/var/log/rspanel/server"`、`max_size_mb = 20`、`retention_days = 30`、`archive_max_mb = 512`；
  - `[retention]`：`access_event_days = 90`（`site_log_days = 14` 预留给后续站点日志清理配置）；
  - agent `[log]`：`level`、`dir = "/var/log/rspanel/agent"`、`file_enabled = true`、`max_size_mb = 20`、`retention_days = 30`、`archive_max_mb = 512`。
- 默认值适合 1C1G 小内存设备：写文件失败自动降级 stderr 并打印一次错误，不影响主服务；归档压缩/清理在轮转时执行。

## 9. 安全与异常约束

- 只允许读取固定根路径下的受管日志：面板日志只允许 `server|agent|ctl` 枚举；站点日志只允许已登记站点；容器日志只允许合法容器 ID/名称；systemd 日志只允许合法 unit 名；归档下载只允许固定 basename，拒绝 `..`、`/`、符号链接与硬链接逃逸。
- 输出上限：单次查询默认 200 行、最大 2000 行；单次响应最大 1 MiB；压缩归档解压上限 10 MiB；流式跟随限速并设置最大连接时长；慢消费者断开并清理。
- 所有日志写入前做字段脱敏；日志查看页面按文本展示，禁止脚本执行；日志下载/清理写审计。
- 日志目录写满/权限错误：面板日志降级 stderr 并记录一次性错误；查询返回明确错误（`insufficient_storage`/权限错误映射），不导致进程 panic。
- 服务/容器/站点日志不存在：返回空结果与说明，不返回 500。

## 10. N1 验收要点

- 默认配置全新安装后：`/var/log/rspanel/server/server.log`、`/var/log/rspanel/agent/agent.log` 自动创建并持续写入，权限符合 §2；达到阈值/日期后生成 `.gz` 归档并按保留策略清理（可用缩短阈值测试）。
- SQL 中不出现原始服务/站点/容器日志；`audit_logs`/`job_logs` 清理任务按天分批工作并写审计，保留配置生效。
- 日志中心 `/logs` 可查看面板日志、服务日志、站点（Nginx 已安装）日志、容器日志（Docker 已安装）、Compose 栈日志，支持过滤/行数/跟随/复制/下载；等待/空/错误状态完整。
- 权限 `logs:read`/`logs:manage` 与内建角色生效；无权限用户被拒绝；下载/清理/敏感日志访问写审计；路径/unit/容器参数注入测试通过。
- Agent RPC 与 Server API 契约测试、输出上限/大日志/压缩归档/磁盘满降级测试通过。
- `components.install` 安装 Docker 的默认 `daemon.json` 保持日志轮转（已有配置不覆盖）；站点渲染写入的受管日志路径与 logrotate 配置经验证。
- 中英双语日志中心文案与用户手册章节同步；`docs/features.md`/`roadmap.md`/`CHANGELOG.md` 更新；未验证平台明确记录。
