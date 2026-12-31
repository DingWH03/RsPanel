# 计划任务与备份模块（scheduler-backup，v0.2 规划）

> 实现状态（v0.1.0 未发布）：已提供 5 段 cron 解析与下次触发计算基础库；调度执行器、备份策略/恢复/保留清理待 v0.2 实现。

> 状态：**v0.1 不实现**（用户已确认首期范围不含本模块）。本文作为架构与数据预留设计，M5 后按路线图启动；实现前需补充详细协议、权限与验收评审。

## 1. 职责与边界

- **计划任务（Scheduler）**：按时间计划触发面板动作（如站点重新应用/证书续期、数据库备份）或受控系统命令；记录执行历史/日志；并发与错过执行策略。
- **备份（Backup）**：对站点配置/数据、数据库实例、Compose 应用数据、面板配置/元数据库执行备份，输出到本地目录或远程存储（S3 兼容、WebDAV），支持保留策略、完整性校验、下载与恢复。
- **实现位置**：Server 侧 `rspanel-scheduler`（调度器、策略、记录、存储适配、恢复编排）+ Agent 侧备份/恢复执行能力（由 `rspanel-scheduler` 的 agent 侧模块或复用 `sites`/`database`/`containers` 能力组合）；不运行任意未受控脚本。
- **不负责**：通用监控/告警系统、云厂商快照 API、跨主机协调一致性备份；多机阶段每个备份策略按 `host_id` 绑定目标主机，由 server 调度、目标主机 Agent 执行并上传到共享/本地存储（非跨主机分布式事务）。

## 2. 计划任务设计

### 2.1 任务模型

- 表 `cron_jobs`：`id`、`host_id`（目标主机，必填；面板级动作可用 `local`）、`name`、`schedule`（cron 表达式，固定采用 5 段：分 时 日 月 周，标准解析并校验；不支持秒级）、`timezone`（IANA 时区，默认 `UTC` 或面板设置）、`kind`（`panel_action` / `backup_policy`；不提供任意 `command`）、`payload_json`、`enabled`、`last_run_at`、`next_run_at`、`created_by`、`created_at`、`updated_at`。
- `panel_action`：调用内置安全动作（如 `sites.apply(site_id)`、`certificates.renew`、`backup.run(policy_id)`）；不允许引用不存在的动作或任意 RPC。
- **不提供任意 `command` 计划任务**；如未来需要自定义动作，仅通过 WASM 插件/受控 hook 并需新 ADR，优先内置动作。
- 调度器：server 进程内 tick（每分钟对齐，检查 `next_run_at <= now`），条件更新防重复触发；创建 `Job`（kind=`scheduler.run` 或直接对应动作 Job，设置 `created_by=system` 并关联 `cron_job_id` 于参数/审计）；记录 `last_run_at` 与下次时间。
- 错过执行：server 停机期间错过的计划默认**不补跑**（`Persistent` 语义可选，但避免重启风暴；记录跳过/错过事件）；`overlap` 策略：默认禁止同一任务并发（上次未结束则跳过并记录），可配置允许/排队。
- 权限与审计：管理 `scheduler:read/manage`（v0.2 新增权限，需同步 RBAC 与主机范围校验）；执行历史写 Job/审计（system actor + 关联创建者，Job/审计含 `host_id`）。
- 与任务/Job 系统关系：计划任务触发标准 Job 流程（状态、日志、SSE、取消、并发限额复用），不另建执行队列。

## 3. 备份与恢复设计

### 3.1 对象与存储

- `backup_policies`：`id`、`host_id`、`name`、`target_type`（`site`/`database`/`stack`/`panel_config`）、`target_id`、`schedule_cron`（固定 5 段）、`timezone`、`storage_id`、`retention_json`（如保留最近 N 份/天数/GFS 策略）、`enabled`、`created_at`、`updated_at`。
- `backup_storages`：`id`、`name`、`kind`（`local`/`s3`/`webdav`）、`config_json`（非敏感项）、`secret_id`（S3 AK/SK、WebDAV 密码等加密存储）、`status`、`updated_at`（存储全局可用，供多主机策略共享）。
- `backup_records`：`id`、`host_id`、`policy_id` NULL（手动备份）、`job_id`、`status`（`pending/running/succeeded/failed/canceled`）、`size_bytes`、`checksum`（归档 SHA-256）、`artifact_path`/`object_key`、`started_at`、`finished_at`、`error_message`；索引 `(host_id, policy_id, started_at)`。
- 产物格式：受管目录内打包为归档（tar.zst 或按类型专用 dump 压缩）；元数据 JSON（类型、版本、源、时间、工具版本、文件清单/校验和）随包或旁置；加密可选（v0.2 评估，使用主密钥/用户提供的备份口令，避免明文敏感数据外泄；至少数据库备份包含密文/脱敏说明）。

### 3.2 备份执行（Agent 侧）

| 目标 | 内容 | 方式/工具 |
|------|------|-----------|
| `site` | 站点配置（受管 Nginx 片段）、可选静态根目录（大目录可配置排除/包含）、可选证书（默认不含私钥；包含私钥必须显式选项且归档加密） | 读取受管文件打包；需与 apply 一致性（锁/版本哈希） |
| `database` | MySQL/MariaDB：`mysqldump`/`mariadb-dump --single-transaction`（参数化、受保护凭据）；PostgreSQL：`pg_dump`（自定义格式/压缩）；Redis：RDB/AOF 复制（按环境探测，确保一致性） | 流式输出到临时文件/直接上传；校验退出码与文件非空 |
| `stack` | Compose 文件/.env（敏感变量用 secret 引用/加密）、命名卷或绑定的受管数据目录（docker run 临时容器 tar 卷 / 直接打包绑定目录） | `docker compose` 配置 + 卷归档；一致性策略（应用停机可选/文件系统快照否）；v0.2 先支持绑定目录/卷 tar |
| `panel_config` | 元数据库导出（SQLite 在线备份 API / PG dump / MySQL dump）、配置模板（server.toml/agent.toml 脱敏或加密）；**主密钥默认不包含在自动备份中**，需管理员独立加密备份并提示 | 在线一致性备份 |

- 执行流程：`backup_policy` 触发 Job（或手动 `POST /backup-policies/{id}/run`）→ 校验存储可用/磁盘空间 → Agent 生成临时归档（0700 临时目录、权限限制、流式压缩/上传）→ 计算 SHA-256 → 上传到存储（S3 分片/WebDAV PUT）→ 成功后写 `backup_records` 并清理临时文件 → 应用保留策略删除过期备份（仅删本面板创建的产物，删除前校验记录/路径前缀）→ 写审计。
- 失败处理：保留临时文件策略（失败时保留日志/部分文件可配置清理）、记录错误、通知/告警；重试策略由用户/调度决定；上传中断可续传（S3 multipart / WebDAV 视能力）列为增强。
- 存储凭据加密存储且不回显；本地存储路径必须在受管/允许根下，校验权限与路径安全；S3 使用 HTTPS + 可选自定义 CA（配置路径），不记录 AK/SK。
- 保留策略：默认保留最近 7 份或 30 天（可配置），删除前校验记录、对象键前缀、存储类型，防止误删非本面板对象；删除动作写审计。

### 3.3 恢复

- 恢复是高危操作：需 `backups:manage`（或独立恢复权限）+ 二次确认（输入目标名称/选择覆盖策略）；服务器侧先校验记录 checksum/存在性，再创建 Job。
- 恢复流程：从存储下载/读取到临时目录并校验 SHA-256/格式 → 检查目标类型与版本兼容 → 备份当前目标（回滚点）→ 按类型停止/替换/导入（站点：校验后 apply；数据库：导入 SQL/恢复 dump 到指定实例/库（覆盖语义明确）；stack：停止并恢复卷/目录再 `up`）→ 验证（配置校验/服务状态/连接测试）→ 失败回滚到恢复前状态（可能依赖预备份）→ 审计成功/失败。
- 恢复不绕过权限模型、不执行归档内任意脚本（仅解释本面板生成的受控元数据格式；拒绝路径穿越/特殊文件）；目标路径必须在受管范围。
- 恢复演练/下载：v0.2 至少提供备份下载（权限/审计）与列表/校验；自动恢复演练列为后续。

## 4. 数据模型与 API（v0.2 预留）

- 表定义见 [data-model.md](../data-model.md) §3.10（`cron_jobs`、`backup_policies`、`backup_storages`、`backup_records`）。
- 预留权限：`scheduler:read/manage`、`backups:read/manage`（加入 `rspanel-core::permissions` 与内置角色：operator 授予，viewer 只读）。浏览器 API 规划前缀：
  - `/api/v1/cron-jobs`（CRUD、run-now、执行历史 `/cron-jobs/{id}/runs`）
  - `/api/v1/backup-storages`（CRUD、test）
  - `/api/v1/backup-policies`（CRUD、run、records）
  - `/api/v1/backup-records/{id}`（详情、download、restore、delete）
- 事件：`job` topic 复用；`backups` topic（`backup.completed`、`backup.failed`、`restore.completed`）供 UI/告警消费。
- 审计动作：`cron_jobs.*`、`backup_storages.*`、`backup_policies.*`、`backups.run/download/restore/delete`。

## 5. 与现有模块的关系

- 证书续期：v0.2 可将 ACME 自动续期纳入调度器（当前 v0.1 由 server 内部日常检查器实现，可后续合并）。
- 数据库：复用 `rspanel-database` 的连接/凭据获取与 `rspanel-pkg` 工具探测；备份/恢复适配 trait 定义在 `rspanel-scheduler` 内（组合数据库能力，避免循环依赖）。
- 应用模板：manifest 可声明 `backup` 元数据（数据路径/卷），供备份策略选择；不执行任意脚本。
- 插件：插件可通过 host ABI 触发通知/记录，但不直接拥有备份文件访问权（后续评估插件扩展备份存储）。

## 6. v0.2 验收要点（规划）

- 调度：5 段 cron 解析/时区/错过执行/重叠策略测试；执行历史与 Job 关联；权限/审计；`host_id` 路由与主机范围校验（多机）。
- 备份：站点配置、三种数据库引擎、Compose 数据、面板配置至少各一条端到端备份/校验/保留/下载；S3 与 WebDAV（可用测试服务或 mock）上传/删除；凭据不泄露且路径安全。
- 恢复：至少站点与数据库恢复流程 + 失败回滚验证；校验和/路径穿越/脚本拒绝测试；恢复需确认与审计。
- 性能：备份流式处理不随大小显著增长内存；临时目录/磁盘空间检查；并发限制避免影响主机。
