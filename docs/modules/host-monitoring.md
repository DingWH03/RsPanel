# 主机概览与监控模块（host-monitoring）

> 实现状态（v0.1.0 未发布）：已实现 `/proc` 指标快照/短时内存历史、Server 1m/5m rollup 持久化/降采样/保留清理、SSE `host.metrics` 实时快照、进程列表与终止、systemd 服务操作/日志、Job+SSE、仪表盘历史曲线；开销/准确度基准记录待补。

## 1. 职责与边界

- **Agent（`rspanel-host`）**：采集主机静态信息与运行指标；提供指标快照/范围查询；进程列表与结束进程；systemd 服务列表、状态、日志与启停重启操作。
- **Server**：接收/拉取指标并按 `host_id` 聚合持久化；提供 `/hosts/{host_id}/...` 概览/历史曲线 API；任务化服务/进程操作；主机范围权限与审计；SSE 实时推送（含 `host_id`）。v0.1 只有 `local`，API/表/事件从开始带主机维度。
- **不负责**：容器级资源统计（由容器模块提供）、跨节点聚合（v0.1 单机）、告警规则评估（告警模块消费指标/事件）。

## 2. 数据来源与采样（Agent）

| 指标 | 来源 | 说明 |
|------|------|------|
| CPU 使用率/核心 | `/proc/stat` | 差分计算 user/system/idle/iowait/steal；按总核与单核可选 |
| 负载 | `/proc/loadavg` | 1/5/15 分钟 |
| 内存/交换 | `/proc/meminfo` | total/available/free/buffers/cached/swap |
| 磁盘容量/使用率 | `statvfs`（挂载点列表 `/proc/mounts` 过滤伪文件系统） | 显示挂载点、设备、文件系统、总/已用/可用 |
| 磁盘 I/O | `/proc/diskstats` | 读写字节/次数/IOPS 差分 |
| 网络 | `/proc/net/dev` + `/sys/class/net/*` | 每接口收发字节/包/错误/速率；忽略 lo（可在详情展示） |
| 系统信息 | `/etc/os-release`、`uname`、`/proc/cpuinfo`、`/proc/uptime`、hostname | 启动后/低频刷新 |
| 进程 | `/proc/<pid>/stat`、`status`、`cmdline` | 列表分页/排序，CPU/内存/状态/用户/启动时间 |
| 服务 | systemd（`systemctl show/list-units` 或 D-Bus） | 活跃状态、子状态、启用状态、描述、主 PID |

- 采样周期默认 1s（配置）；Agent 内环形缓冲保存 1s×60 与 1m×5m（用于断连回补/范围查询）；采样在阻塞线程池执行，读取失败（如容器环境 `/proc` 缺失字段）降级为 `null`/0 并标记部分指标不可用，不 panic。原始累计计数器（网络/磁盘字节）在 Agent 侧差分转为速率（`*_rate_bps`）后推送/入库，快照中可保留总量；指标语义/聚合（gauge/rate/counter）见 [data-model.md](../data-model.md) §3.5。
- 首采样：CPU 差分需要前一次样本，首次仅建立基线（返回 0 或从上一次启动缓存估算），避免虚假尖峰。

## 3. Agent RPC

| 方法 | 参数要点 | 返回 |
|------|----------|------|
| `host.info` | `{}` | 主机名、OS、内核、架构、虚拟化（可选）、CPU 型号/核数、总内存、启动时间、`host_id`（由 Agent 配置/注册确定）与 `machine_id`（/etc/machine-id，仅属性用于克隆/重装提示，不作为主键） |
| `host.metrics.snapshot` | `{}` | 当前瞬时指标（CPU、内存、负载、磁盘列表、网络列表、运行时间；含 `host_id`） |
| `host.metrics.range` | `{ from_ms, to_ms, interval_ms, metrics? }` | Agent 环形缓冲内可用范围点（`available_from_ms` 标注） |
| `host.process.list` | `{ sort: "cpu"|"mem"|"pid", limit, cursor? , query? }` | 进程列表分页（pid、ppid、name、user、cpu_pct、mem_rss_bytes、state、started_at） |
| `host.process.kill` | `{ pid, signal: "TERM"|"KILL" }` | 结束结果；校验 PID 存在与信号白名单 |
| `host.service.list` | `{ unit_type?: "service", state?: ..., limit, cursor? }` | systemd 服务列表 |
| `host.service.action` | `{ unit, action: "start"|"stop"|"restart"|"reload"|"enable"|"disable" }` | Job/同步结果；校验 unit 名安全字符与 action 白名单 |
| `host.service.logs` | `{ unit, lines?: 200, since_ms? }` | 日志尾部（journalctl 参数化调用；输出上限） |

- 服务启停/重启为可能耗时操作：通过 Job 执行（`host.service.action` kind），Agent 方法可同步等待 systemd 完成并返回；超时/失败返回结构化错误。
- 进程结束需要二次确认参数与校验关键进程提示（前端展示 + 服务端参数校验，避免误杀 PID 1 等；Agent 拒绝 pid <= 1）。

## 4. Server API

| 方法与路径 | 权限 | 说明 |
|------------|------|------|
| `GET /api/v1/hosts/{host_id}/overview` | `host:read`（+主机范围） | 概览卡片：静态信息 + 最新指标 + 系统负载 + 健康摘要 |
| `GET /api/v1/hosts/{host_id}/health` | `host:read` | 主机连接/心跳/能力/离线原因（不含敏感细节） |
| `GET /api/v1/hosts/{host_id}/metrics?from=&to=&metric=&step=` | `host:read` | 历史曲线（按 `host_id`，自动降采样；实时窗口可读内存/Agent 缓冲） |
| `GET /api/v1/hosts/{host_id}/processes?sort=&limit=&cursor=&q=` | `host:read` | 进程列表 |
| `POST /api/v1/hosts/{host_id}/processes/{pid}/kill` | `host:manage` | 结束进程（体 `{signal, confirm:true}`；审计） |
| `GET /api/v1/hosts/{host_id}/services?state=&limit=&cursor=&q=` | `host:read` | systemd 服务列表 |
| `POST /api/v1/hosts/{host_id}/services/{unit}/action` | `host:manage` | 启停/重载（`{action}`；返回 Job 202；审计；离线返回 `503 host_offline` + `host_id`） |
| `GET /api/v1/hosts/{host_id}/services/{unit}/logs?lines=` | `host:read` | 服务日志尾部（脱敏/限长；N1 起由 [logging.md](logging.md) 的日志中心统一提供筛选/跟随） |
| `GET /api/v1/hosts` | `hosts:read` | 主机列表/摘要（v0.1 仅 `local` 一行；多机返回可见主机及状态） |

> 路径中的 `{host_id}` 在 v0.1 唯一有效值为 `local`；服务层从第一天按 `host_id` 路由到 `AgentRegistry`，禁止写死本机逻辑。主机健康/离线状态通过 `/hosts` 与 `/hosts/{host_id}/health` 查询；`/readyz` 不反映单个主机状态。

## 5. 数据持久化与事件

- 表：`metric_rollups`（见 [data-model.md](../data-model.md) §3.5）、`hosts`。
- Agent 事件（SSE topic `host`）：批量/逐条 `host.metrics` 快照（1s，payload 含 `host_id`）；`host.agent_status` 在线/离线/心跳由 server 根据连接状态生成（心跳 10s，离线宽限 30s 默认）。
- 浏览器 SSE `host` topic：`host.metrics`、`host.agent_status`；支持 `?host_id=` 过滤并按主机范围过滤。
- 聚合：server Job/后台任务按分钟将 1s 样本归类到 `metric_rollups`（bucket_ms=60000），保留 7 天；每 5 分钟生成 5m 聚合保留 30 天；查询时优先使用合适粒度。
- 指标命名规范：`cpu.usage_pct`、`cpu.core_usage_pct`（dimension=`coreN`）、`mem.total_bytes`、`mem.used_bytes`、`mem.available_bytes`、`swap.used_bytes`、`load.1m/5m/15m`、`disk.used_bytes`（dimension=mount）、`disk.read_rate_bps`/`disk.write_rate_bps`（dimension=device）、`net.rx_rate_bps`/`net.tx_rate_bps`（dimension=iface）。累计计数（`net.rx_bytes_total` 等）只在实时快照/总量中提供，不直接进入 rollup；跨主机聚合：容量/吞吐与进程数 sum，使用率/负载按加权平均或约定 avg，峰值 max（见 [data-model.md](../data-model.md) §3.5）。

## 6. 权限与审计

- 读：`host:read`；服务/进程变更：`host:manage`。
- 审计：`host.process.kill`（pid、名称、信号、结果）、`host.service.action`（unit、action、结果）记录审计；只读不写审计（可选敏感路径除外）。

## 7. 异常与边界

- `/proc` 字段缺失/权限失败：返回空/`null`，UI 显示不可用；不让整个概览失败。
- 主机有大量进程：列表分页 + 限制扫描上限与排序（先全量采样有限字段再排序分页，或按 top 采样）；防止高 CPU 占用。
- 服务名必须通过正则 `^[A-Za-z0-9_.@-]+(\.service)?$` 校验，拒绝路径/选项注入（systemctl 参数数组 + `--` 处理）。
- 目标主机 Agent 不可用：该主机相关 API 返回 `503 host_offline`（Problem Details 带 `host_id`），UI 按主机展示断连和最后更新时间；`/readyz` 仍为 200，其他主机正常。多机注册/心跳/离线/轮换见 [multi-host.md](../multi-host.md) §3。

## 8. v0.1 验收要点

- 在 Debian/Ubuntu、Fedora 系与 Arch（至少一种架构）真实/容器环境验证指标采集、进程/服务列表与启停操作。
- 负载/CPU 差分在连续采样下准确无负值；历史曲线查询返回点数受上限约束。
- 采样开销满足 [performance.md](../performance.md) 目标；进程大量时的分页/排序有基准。
- 服务操作、杀进程的权限/审计/参数注入测试通过；Agent 断连降级表现符合预期。

## 9. 后续

- 磁盘 SMART、网络连接（ss）、GPU、传感器等扩展指标；自定义指标采集插件（通过 host ABI 扩展）。
- 多节点时 `hosts` 列表与跨主机聚合；告警规则支持按主机维度过滤。


## 主机工具箱与受控清理（ISSUE-035）

- 只读摘要：`GET /api/v1/hosts/{host_id}/system/toolbox`（`host:read`）→ Agent `host.toolbox.info`，返回主机名、OS/内核、运行时间、时区、包管理器探测、journald 占用、重启提示与 Docker/journalctl 可用性；`GET /api/v1/hosts/{host_id}/system/updates` 只读检查 apt/dnf/pacman 可用更新（最多返回 100 项/总数）。
- 受控变更（均要求 `host:manage` + CSRF + `confirm=true` + 审计，目标仅 `local`）：
  - `POST /api/v1/hosts/{host_id}/system/timezone`：`{timezone}` IANA 语法校验，Agent 校验 `/usr/share/zoneinfo/<tz>` 后优先 `timedatectl set-timezone`，无 systemd 时回退 `/etc/localtime` symlink + `/etc/timezone`。
  - `POST /api/v1/hosts/{host_id}/system/journal/vacuum`：`{days: 1..=365}` → `journalctl --vacuum-time=<days>d`。
  - `POST /api/v1/hosts/{host_id}/system/docker/prune`：`kind=containers|images|volumes|networks` → 对应 `docker <kind> prune -f`（不删除被引用卷/非 dangling 镜像；输出截断）。
- 面板归档/站点日志清理由日志中心现有受控清理接口承担；不提供任意命令执行。
