# 测试指南

本文定义 RsPanel 的测试分层、测试夹具、数据库/系统集成矩阵、安全与性能测试及验收证据要求。性能目标见 [performance.md](performance.md)，发布前门禁见 [release-process.md](release-process.md)。

> 当前对应 v0.1.0 实现：单元/集成/前端测试与 release 跨发行版容器 E2E 已落地；未实际执行的平台/场景必须标记为“未验证”，不得写成通过。

## 1. 测试分层

| 层级 | 范围 | 工具/方式 | 运行时机 |
|------|------|-----------|----------|
| 单元测试 | core 策略/权限/配置解析、Agent 领域逻辑（fake 适配器）、server Service 纯逻辑、前端工具/组件 | `cargo test`（默认单测）、Vitest | 每次提交/PR |
| 属性测试 | 路径规范化/逃逸判定、归档条目校验、权限匹配、分页游标、cron 解析（v0.2） | `proptest` | PR/夜间 |
| 契约测试 | `rspanel-proto` 序列化 golden、OpenAPI 导出漂移、Agent JSON-RPC/事件模型、插件 manifest、前端生成类型一致 | 快照/JSON Schema/生成 diff | PR |
| 集成测试 | Server API 全链路（真实 SQLite/临时目录/假 Agent 或测试 Agent）、三数据库后端、Agent 模块（临时目录/受控环境）、SSE/WS | `#[tokio::test]` + 测试夹具、TestServer | PR/CI |
| 前端测试 | 组件单测、表单/权限/错误映射、路由守卫、关键页面交互 | Vitest + Testing Library、Playwright（后续） | PR |
| 系统/特权集成测试 | systemd/apt/dnf/pacman/Ufw/firewalld/Nginx/Docker/sshd 真实操作 | 一次性 systemd 容器或 VM（Debian/Ubuntu、Fedora、Arch；x86_64/arm64）；`release.yml` 的 `distro-e2e` 矩阵运行 `scripts/distro-e2e.sh`（aarch64 Arch 使用 Arch Linux ARM 官方 rootfs） | 夜间/发布前 |
| 安全测试 | 路径穿越/符号链接/归档攻击/CSRF/越权/SSRF/插件沙箱/注入 | 集成测试用例 + 人工审查清单 | PR + 发布前 |
| 性能基准 | API 延迟、采样开销、流式内存、前端构建体积 | `cargo bench`、压测脚本、构建分析 | 里程碑/发布前 |

## 2. 测试夹具与边界

- **临时目录/临时端口**：所有测试使用隔离临时目录与随机端口，不触碰真实 `~/.ssh`、`/etc`、系统服务或外网；测试结束清理。
- **数据库**：
  - SQLite：每个测试独立临时文件（验证 WAL/锁）或内存（需注意连接语义差异，迁移测试用文件）。
  - PostgreSQL/MySQL：CI service 容器/本地 Docker，通过 `RSPANEL_TEST_POSTGRES_URL`、`RSPANEL_TEST_MYSQL_URL` 提供；未设置时相关测试跳过并输出原因。验证事务/唯一约束/迁移升级与 SQL 方言兼容。
- **Fake Agent / Fake 适配器**：
  - Server 集成测试使用可编程 Fake Agent（实现 `AgentTransport`）：记录调用、注入错误/延迟/事件、模拟能力缺失/断连/超时。
  - Agent 领域 crate 将系统操作抽象为 trait（如 `CommandRunner`、`PackageManager`、`ServiceManager`、`FirewallBackend`、`DockerApi`、`Clock`），单测用 fake/录制输出夹具；真实适配器在系统集成测试覆盖。
- **测试 Agent**：`rspanel-agent` 提供仅测试 feature 的临时 socket/配置与能力覆盖（不改变生产默认安全约束）；server 集成测试可连接真实 Agent（非 root 能力子集或 VM 环境）。
- **时间/随机**：可注入 `Clock` 与 UUID 生成（或断言范围），避免时间敏感测试不稳定；限速/冷却测试使用可控时钟。
- **网络隔离**：单元/集成测试不访问真实外网；SMTP/Webhook/ACME/Docker Registry 使用本地 mock/测试容器/本地 HTTP 服务。

## 3. 重点测试用例矩阵

### 3.1 认证与权限
- 初始化：无 token/过期/重放/弱密码/已初始化拒绝；`setup-token` 文件权限与内容哈希；`reset-admin` 权限。
- 登录：正确/错误密码、限速退避、TOTP 验证/恢复码/时间步重放、禁用用户、会话绝对/空闲过期、会话撤销、CSRF 校验失败、Origin 不一致、Bearer Token 过期/撤销/scope 交集。
- RBAC：`super_admin`/`operator`/`viewer`/自定义角色 × 各模块读/写端点允许/拒绝矩阵；最后 super_admin 保护；内置角色不可修改；权限变更即时生效。
- CORS/安全头：默认无跨域头；CSP/`X-Frame-Options`/`nosniff`/`no-store` 断言。

### 3.2 Agent 协议与安全
- UDS 权限/`SO_PEERCRED`：错误 UID 被拒；socket 缺失时 server 降级。
- JSON-RPC：未知方法、非法 schema、过大请求、批量/畸形输入、超时、连接中断、Agent 重启（`boot_id` 变化）恢复。
- 命令注入：文件名/参数含 `;`、`$()`、反引号、换行、`--` 选项前缀、超长字符串；验证参数数组与 `--` 隔离。
- 路径安全：`../` 穿越、绝对路径越界（受限场景）、符号链接指向外部、硬链接、`/proc/self/fd`、空字节、Unicode 规范化边界；属性测试覆盖解析器。
- 归档安全：zip slip（`../`、绝对路径）、符号链接条目、设备文件、zip bomb（高压缩比/条目爆炸）、setuid/setgid 清理。
- 配置回滚：Nginx 校验失败不改文件；reload 失败回滚并恢复备份；SSH 确认窗口超时自动回滚（server 停止时仍生效）；防火墙 apply 失败快照恢复。

### 3.3 业务模块（每模块黄金路径 + 失败路径）
- 主机：指标计算（CPU 差分、内存、网络/磁盘差分）、无 swap/权限缺失降级、进程分页排序、服务 action 白名单/日志读取。
- 终端/文件：WS 连接/认证/Origin、resize、超时/并发上限、关闭回收；文件原子写/ETag 冲突/上传中断清理/下载 Range。
- 站点：域名/端口冲突、证书域名匹配、ACME 流程（mock/测试 CA）、日志尾部。
- 数据库：引擎能力探测、安装 Job 失败清理、密码不出现在命令行/日志（进程参数断言）、标识符注入、reveal 权限与审计。
- 容器/应用：Docker 不可用引导、compose 校验拒绝危险挂载/privileged、变量 schema 校验与 YAML 注入、安装失败回滚、卷默认保留。
- 安全：UFW/firewalld 规则双向转换（若有差异）、SSH 变更确认/回滚、fail2ban 状态、基线检查超时降级。
- 告警：窗口/冷却/恢复/去重、Webhook 签名与重试、SSRF 地址拒绝（元数据/环回/内网按配置）。
- 插件：包校验/路径穿越/ABI 不匹配/签名；未授权 host call 拒绝；fuel/内存/超时/死循环隔离；iframe 桥来源/请求 ID 校验；KV 配额。

### 3.4 多机与恢复强化（评审修复覆盖）
- Gateway 多路复用帧编解码/流控/取消；`HELLO` 版本协商与能力矩阵；`dependency_missing` vs `agent_out_of_date`。
- 主机注册 token 生命周期/审批/证书 SAN 校验/轮换/吊销/退役；Agent 无入站 TCP 监听断言。
- 远程 Job `reconciling`/`operation_id`/`fencing_token` 对账；旧 token 拒绝 `stale_operation`；非幂等禁止自动重放。
- SSH 等待确认事务在 `kill -9`/Agent 重启于确认窗口内仍自动回滚（未过期恢复定时器、过期立即回滚）；确认 token 重放/配置哈希不匹配拒绝。
- 插件 UI `/plugin-ui/...` ticket 无 Cookie 加载、iframe `event.source` 校验；插件能力主机范围交集与越权拒绝。
- 多机 RBAC 角色绑定/Token host_scope 越权矩阵；单主机离线时 `/readyz` 仍 200、其他主机正常、目标主机返回带 `host_id` 的 `503 host_offline`。

### 3.5 任务、实时与恢复
- Job：创建/状态流转/并发限额/同目标冲突/取消/日志截断/服务重启恢复（租约过期失败）/幂等键重放。
- SSE：认证/主题权限过滤/心跳/Last-Event-ID 重放/慢消费者溢出/断线重连；WS 终端桥接。
- 降级：Agent 离线、数据库不可用、磁盘满模拟、配置应用失败返回错误与恢复。

## 4. 系统与发行版矩阵

| 维度 | 目标 | 说明 |
|------|------|------|
| 发行版 | Debian 12/13、Ubuntu 24.04 LTS、Fedora 最新稳定、RHEL 系代表（Rocky Linux 9/10 或 AlmaLinux/CentOS Stream 之一定版）、Arch Linux | 包管理/服务路径差异；RHEL 系代表在测试计划中固定并记录版本 |
| 架构 | x86_64、arm64 | arm64 参考 Armbian/树莓派类环境；CI 可用模拟/交叉或自托管 runner |
| 初始化 | systemd（必须） | 非 systemd 容器仅用于部分模块测试，不代表完整支持 |
| 数据库后端 | SQLite（默认）、PostgreSQL 16+、MySQL 8+ | 迁移/仓储集成测试 |
| 浏览器 | Chromium、Firefox、Safari 当前主流 | 前端 E2E/手工冒烟 |
| 多机（M7/M8） | 控制面 + ≥2 台远程主机（systemd 容器/VM，至少一台经 NAT/受限网络仍可出站连接） | 注册/审批/证书轮换/吊销/跨主机越权/对账/滚动升级 |

- 系统集成测试用一次性容器（privileged systemd 容器）或 VM 运行，不污染宿主；每个用例后销毁。
- 特权/网络相关（防火墙、sshd、Docker、包安装）在隔离网络/快照 VM 中执行；SSH 测试使用独立端口与临时用户，验证自动回滚不会锁死测试环境。
- 未覆盖平台在验收报告中明确列出为“未验证”，不阻塞但需在发布说明标注。

## 5. 安全与性能验证

- 安全测试清单：见 [security-model.md](security-model.md) §4；每次发布前对认证/授权/Agent/插件/路径/模板/SSRF 逐项核对并记录结果。
- 依赖：`cargo deny check`、`cargo audit`（或 `cargo deny check advisories`）、`pnpm audit`（按严重级）；CI 定期运行。
- 性能基准：按 [performance.md](performance.md) §7 场景执行；结果（环境、命令、数据）记录到验收报告/归档；性能回归（显著超过预算）作为阻塞项评审。
- 前端：生产构建体积报告；关键页面 Lighthouse/手动指标；SSE/终端长列表内存检查。

## 6. 验收与证据

- 每个模块在 `roadmap.md` 的验收项完成后：记录通过的测试命令、环境（OS/架构/后端/浏览器）、未验证项；将用户能力压缩写入 `features.md` 并从 roadmap 移除已完成项；必要时在 `docs/archive/` 保存验收摘要。
- 修复/功能 PR 必须包含对应回归测试；纯文档 PR 无需测试但需通过文档链接检查。
- 不接受“本地能跑/应该没问题”作为验收证据；CI 或可复现命令/日志为准。
