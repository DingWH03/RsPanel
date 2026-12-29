# 主机概览与监控模块（host-monitoring）

## 1. 职责与边界

- **Agent（`rspanel-host`）**：采集主机静态信息与运行指标；提供指标快照/范围查询；进程列表与结束进程；systemd 服务列表、状态、日志与启停重启操作。
- **Server**：接收/拉取指标并聚合持久化；提供概览/历史曲线 API；任务化服务/进程操作（或同步轻操作）；权限与审计；SSE 实时推送。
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

- 采样周期默认 1s（配置）；Agent 内环形缓冲保存 1s×60 与 1m×5m（用于断连回补/范围查询）；采样在阻塞线程池执行，读取失败（如容器环境 `/proc` 缺失字段）降级为 `null`/0 并标记部分指标不可用，不 panic。
- 首采样：CPU 差分需要前一次样本，首次仅建立基线（返回 0 或从上一次启动缓存估算），避免虚假尖峰。

## 3. Agent RPC

| 方法 | 参数要点 | 返回 |
|------|----------|------|
| `host.info` | `{}` | 主机名、OS、内核、架构、虚拟化（可选）、CPU 型号/核数、总内存、启动时间、主机 ID（`/etc/machine-id` 或生成持久化） |
| `host.metrics.snapshot` | `{}` | 当前瞬时指标（CPU、内存、负载、磁盘列表、网络列表、运行时间） |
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
| `GET /api/v1/hosts/local/overview` | `host:read` | 概览卡片：静态信息 + 最新指标 + 系统负载 + 健康摘要 |
| `GET /api/v1/hosts/local/metrics?from=&to=&metric=&step=` | `host:read` | 历史曲线（自动降采样；实时窗口可读内存/Agent 缓冲） |
| `GET /api/v1/hosts/local/processes?sort=&limit=&cursor=&q=` | `host:read` | 进程列表 |
| `POST /api/v1/hosts/local/processes/{pid}/kill` | `host:manage` | 结束进程（体 `{signal, confirm:true}`；审计） |
| `GET /api/v1/hosts/local/services?state=&limit=&cursor=&q=` | `host:read` | systemd 服务列表 |
| `POST /api/v1/hosts/local/services/{unit}/action` | `host:manage` | 启停/重载（`{action}`；返回 Job 202；审计） |
| `GET /api/v1/hosts/local/services/{unit}/logs?lines=` | `host:read` | 服务日志尾部（脱敏/限长） |
| `GET /api/v1/hosts` | 认证 | 主机列表（v0.1 仅 local；为多节点预留） |

> 路径中的 `local` 为 v0.1 固定主机 ID；实现内部以 `host_id` 参数化，不将本机逻辑写死在业务层。

## 5. 数据持久化与事件

- 表：`metric_rollups`（见 [data-model.md](../data-model.md) §3.5）、`hosts`。
- Agent 事件（SSE `host.metrics`）：批量/逐条 `host.metrics` 快照（1s）；`host.agent_status` 由 server 根据连接状态生成。
- 浏览器 SSE `host` topic：`host.metrics`（约 1s 推送最新快照/摘要）、`host.agent_status`。
- 聚合：server Job/后台任务按分钟将 1s 样本归类到 `metric_rollups`（bucket_ms=60000），保留 7 天；每 5 分钟生成 5m 聚合保留 30 天；查询时优先使用合适粒度。
- 指标命名规范：`cpu.usage_pct`、`cpu.core_usage_pct`（dimension=`coreN`）、`mem.total_bytes`、`mem.used_bytes`、`mem.available_bytes`、`swap.used_bytes`、`load.1m/5m/15m`、`disk.used_bytes`（dimension=mount）、`disk.read_bytes`/`disk.write_bytes`（dimension=device）、`net.rx_bytes`/`net.tx_bytes`（dimension=iface）、`net.rx_rate_bps`/`net.tx_rate_bps`。

## 6. 权限与审计

- 读：`host:read`；服务/进程变更：`host:manage`。
- 审计：`host.process.kill`（pid、名称、信号、结果）、`host.service.action`（unit、action、结果）记录审计；只读不写审计（可选敏感路径除外）。

## 7. 异常与边界

- `/proc` 字段缺失/权限失败：返回空/`null`，UI 显示不可用；不让整个概览失败。
- 主机有大量进程：列表分页 + 限制扫描上限与排序（先全量采样有限字段再排序分页，或按 top 采样）；防止高 CPU 占用。
- 服务名必须通过正则 `^[A-Za-z0-9_.@-]+(\.service)?$` 校验，拒绝路径/选项注入（systemctl 参数数组 + `--` 处理）。
- Agent 不可用：概览/服务 API 返回 `503 agent_unavailable`，UI 展示断连和最后更新时间。

## 8. v0.1 验收要点

- 在 Debian/Ubuntu、Fedora 系与 Arch（至少一种架构）真实/容器环境验证指标采集、进程/服务列表与启停操作。
- 负载/CPU 差分在连续采样下准确无负值；历史曲线查询返回点数受上限约束。
- 采样开销满足 [performance.md](../performance.md) 目标；进程大量时的分页/排序有基准。
- 服务操作、杀进程的权限/审计/参数注入测试通过；Agent 断连降级表现符合预期。

## 9. 后续

- 磁盘 SMART、网络连接（ss）、GPU、传感器等扩展指标；自定义指标采集插件（通过 host ABI 扩展）。
- 多节点时 `hosts` 列表与跨主机聚合；告警规则支持按主机维度过滤。
