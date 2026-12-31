# RsPanel 数据模型

本文定义 `rspanel-server` 元数据库的逻辑模型、主机作用域字段、字段约定、索引/保留策略、迁移规则与 SQLite/PostgreSQL/MySQL 映射。宿主实际状态（Nginx 配置、systemd 单元、Docker 资源、受管文件等）不在本模型中，由 Agent 侧实际状态与模块文档描述。

> 当前为设计基线；M1 落地 `crates/rspanel-storage/migrations/{sqlite,postgres,mysql}/` 与仓储实现，调整字段需同步更新本文。多机设计详见 [multi-host.md](multi-host.md) §5。

## 1. 通用约定

| 项 | 约定 |
|----|------|
| 主键 | `id TEXT/CHAR(36)`，UUID v7 小写字符串（时间有序）；本地主机保留 `hosts.id = 'local'` |
| 主机作用域 | 所有宿主作用域表含 `host_id`（v0.1 固定 `'local'`，迁移回填）；唯一约束按主机复合（见各表）；删除主机默认 `RESTRICT`（资源需迁移/清理后才可退役/删除） |
| 时间 | `INTEGER/BIGINT` UTC epoch 毫秒；可空时间用 `NULL`；API 输出 RFC 3339 |
| 布尔 | 逻辑 `BOOLEAN`；SQLite `INTEGER CHECK (x IN (0,1))`，PostgreSQL `BOOLEAN`，MySQL `TINYINT(1)` |
| 枚举 | 存储稳定小写下划线字符串；数据库可加 CHECK（SQLite/PostgreSQL），MySQL 用 VARCHAR + 应用校验 |
| JSON | 逻辑 JSON 对象/数组；三后端统一存 `TEXT`（UTF-8 JSON，应用层 serde 校验） |
| 命名 | 表/列 `snake_case`；索引 `idx_<table>_<cols>`；唯一索引 `uq_<table>_<cols>` |
| 敏感数据 | 不存明文密码/token/私钥；存 `*_secret_id` 引用或密文列（`ciphertext`/`nonce`/`key_version`/`aad`） |
| 宿主管路径 | 控制面不保存受管宿主绝对路径（证书/Stack/数据库数据目录等由 Agent 解析并在 `observed_json` 回传只读展示）；`sites.root_path` 是用户为该主机配置的期望路径，仅在 `host_id` 作用域内作为声明式期望配置，不用于 server 侧 IO |
| 乐观并发 | 需要并发保护的表带 `version INTEGER NOT NULL DEFAULT 1`（如 `sites`、`database_instances`、`app_stacks`、用户/角色、`hosts`） |
| 外键 | 逻辑外键；SQLite 开启 `PRAGMA foreign_keys=ON`，PG/MySQL 使用 InnoDB/约束；删除策略在字段说明标注（RESTRICT/CASCADE/SET NULL） |

### 1.1 类型映射

| 逻辑类型 | SQLite | PostgreSQL | MySQL (8+) |
|----------|--------|------------|------------|
| ID / UUID 字符串 | `TEXT` | `CHAR(36)` | `CHAR(36)` |
| 时间戳 ms | `INTEGER` | `BIGINT` | `BIGINT` |
| 布尔 | `INTEGER`（CHECK 0/1） | `BOOLEAN` | `TINYINT(1)` |
| 整数 | `INTEGER` | `INTEGER` / `BIGINT` | `INT` / `BIGINT` |
| 大文本/JSON | `TEXT` | `TEXT` | `LONGTEXT`/`TEXT` |
| 二进制密文 | `BLOB` | `BYTEA` | `LONGBLOB`/`VARBINARY` |
| 浮点 (avg/min/max/last) | `REAL` | `DOUBLE PRECISION` | `DOUBLE` |
| 自动时间列 | 应用写入（不用触发器） | 应用写入 | 应用写入 |

## 2. 实体关系概览

```mermaid
erDiagram
    hosts ||--o{ host_group_members : grouped
    host_groups ||--o{ host_group_members : contains
    hosts ||--o{ sites : hosts
    hosts ||--o{ certificates : hosts
    hosts ||--o{ database_instances : hosts
    hosts ||--o{ app_stacks : hosts
    hosts ||--o{ jobs : targets
    hosts ||--o{ audit_logs : targets
    hosts ||--o{ access_events : monitors
    hosts ||--o{ metric_rollups : emits
    hosts ||--o{ alert_events : affects
    hosts ||--o{ host_enrollment_tokens : enrolls

    users ||--o{ user_roles : has
    roles ||--o{ user_roles : assigned
    users ||--o{ sessions : owns
    users ||--o{ api_tokens : owns
    users ||--o{ jobs : creates
    users ||--o{ audit_logs : acts

    alert_rules ||--o{ alert_events : triggers
    alert_events ||--o{ alert_deliveries : notifies
    alert_channels ||--o{ alert_deliveries : sends

    sites ||--o{ certificates : uses
    database_instances ||--o{ database_accounts : contains
    plugins ||--o{ plugin_permissions : granted
    plugins ||--o{ plugin_kv : stores
```

## 3. 表清单与字段

### 3.1 身份、权限与会话

**`users`**：`id`、`username`（唯一，应用层规范化为小写）、`display_name`、`email` NULL、`password_hash`（Argon2id PHC）、`status`（`active`/`disabled`/`locked`）、`totp_enabled`、`totp_secret_secret_id` NULL、`totp_last_used_step` NULL、`recovery_codes_hash` NULL（JSON 数组）、`failed_login_count`、`locked_until` NULL、`last_login_at` NULL、`created_at`、`updated_at`、`version`。索引：`uq_users_username(username)`。

**`roles`**：`id`、`name`（唯一；内置 `super_admin`/`operator`/`viewer`）、`description`、`built_in`、`permissions_json`（权限字符串数组，`*` 仅 super_admin）、`created_at`、`updated_at`、`version`。索引：`uq_roles_name(name)`。

**`user_roles`**（角色绑定，含主机范围）：`user_id`（FK → users CASCADE）、`role_id`（FK → roles RESTRICT）、`scope_type`（`global`/`host_group`/`host`，v0.1 仅 `global`）、`scope_id`（`scope_type=global` 时为固定空串 `''`，否则为主机/主机组 ID）、`created_at`；唯一 `uq_user_roles(user_id, role_id, scope_type, scope_id)`；索引 `idx_user_roles_role(role_id)`、`idx_user_roles_scope(scope_type, scope_id)`。`global` 绑定表示全部主机（含未来新增主机）；`host`/`host_group` 绑定仅覆盖对应主机。至少保留一个 `global` 范围启用的 `super_admin`。

**`sessions`**：`id`、`user_id`（FK CASCADE）、`token_hash`（唯一）、`csrf_hash`、`created_at`、`last_seen_at`、`expires_at`、`idle_expires_at`、`ip`、`user_agent`、`revoked_at` NULL。索引：`uq_sessions_token_hash`、`idx_sessions_user_id(user_id)`、`idx_sessions_expires_at(expires_at)`。

**`api_tokens`**：`id`（同时为 `token_id` 前缀）、`user_id`（FK CASCADE）、`name`、`token_hash`（唯一）、`scopes_json`（权限字符串数组）、`host_scope_json`（`{"type":"all"}` 或 `{"type":"hosts","ids":[...]}` / `{"type":"groups","ids":[...]}`；v0.1 仅 `all`）、`created_at`、`last_used_at` NULL、`expires_at` NULL、`revoked_at` NULL。索引：`uq_api_tokens_token_hash`、`idx_api_tokens_user_id(user_id)`。

### 3.2 系统设置、密钥、主机与初始化

**`settings`**：`key VARCHAR(128)` 主键、`value_json TEXT`、`updated_at`、`updated_by` NULL。仅存非敏感全局设置；敏感值禁止放此表。

**`secrets`**（信封加密密文仓）：`id`、`name`、`kind`（`password`/`private_key`/`api_token`/`totp`/`generic`）、`ciphertext`、`nonce`、`key_version`、`aad`（按用途绑定，如 `database_instance:<id>:admin`、`database_account:<instance_id>:<account_id>`、`alert_channel:<secret_id>`、`app_source:<source_id>:auth`）、`created_at`、`updated_at`、`created_by` NULL。索引：`idx_secrets_kind(kind)`。主密钥 `/var/lib/rspanel/server/master.key`（32 字节，0600 `rspanel`）；轮换见 [security-model.md](security-model.md)。

**`bootstrap_state`**（单行/KV）：`initialized_at`、`setup_token_hash`、`setup_token_expires_at`、`setup_token_used_at` 等；初始化完成后清空 token 哈希。

**`idempotency_keys`**：`user_id`、`host_id`（默认 `local`，纯控制面请求可使用 `''`）、`scope`（路由/操作标识）、`key` 复合唯一；`request_hash`、`job_id`/`response_json`、`created_at`、`expires_at`（默认 24h）；定时清理过期项。

**`hosts`**（v0.1 仅一行 `id='local'`；多机扩展核心表）

| 列 | 类型 | 说明 |
|----|------|------|
| `id` | VARCHAR(64) | 主键；本地固定 `local`；远程为控制面生成的 UUIDv7 |
| `name` | VARCHAR(128) | 展示名（唯一） |
| `status` | VARCHAR(16) | `pending`/`online`/`offline`/`disabled`/`retired`/`upgrading`/`error` |
| `transport` | VARCHAR(16) | `unix`（本地）或 `gateway`（远程出站 mTLS） |
| `host_group_id` | ID NULL | 主组（或使用 `host_group_members` 多对多；实现时二选一并同步本文） |
| `labels_json` | TEXT NULL | 标签/组织信息 |
| `agent_version` / `protocol_version` | VARCHAR(32) NULL | Agent 与协议版本（semver） |
| `os_info_json` | TEXT NULL | OS/架构/内核等属性（非身份） |
| `machine_id` | VARCHAR(128) NULL | `/etc/machine-id` 属性，仅用于克隆/重装提示 |
| `cert_fingerprint` / `cert_serial` | VARCHAR(128) NULL | 当前客户端证书指纹/序列号（远程） |
| `cert_expires_at` / `cert_rotated_at` | BIGINT NULL | 证书有效期/最近轮换时间 |
| `last_seen_at` | BIGINT NULL | 最近心跳时间 |
| `enrolled_at` / `enrolled_by` | BIGINT / ID NULL | 注册时间与创建者 |
| `retired_at` | BIGINT NULL | 退役时间 |
| `created_at` / `updated_at` / `version` | 常规 | 时间与乐观锁 |

索引：`uq_hosts_name(name)`、`idx_hosts_status(status)`、`idx_hosts_group(host_group_id)`、`idx_hosts_cert_serial(cert_serial)`。

**`host_groups`**：`id`、`name`（唯一）、`description`、`created_at`、`updated_at`。**`host_group_members`**：`host_group_id`（FK CASCADE）、`host_id`（FK CASCADE）、`created_at`；主键 `(host_group_id, host_id)`（若采用多对多）。

**`host_enrollment_tokens`**：`id`、`token_hash`（唯一）、`name`、`created_by`、`target_group_id` NULL、`labels_json` NULL、`auto_approve` BOOLEAN、`expires_at`、`used_at` NULL、`used_by_host_id` NULL、`created_at`。索引 `uq_host_enrollment_tokens_token_hash`。

**`host_revoked_certificates`**：`serial`（主键）、`host_id`、`fingerprint`、`revoked_at`、`reason`；Gateway 连接校验时实时检查（配合过期清理）。

**GA 私钥/证书文件**（不在 DB）：`/etc/rspanel/gateway/tls.crt|key`（Gateway 服务端证书）、`/etc/rspanel/gateway/ca.crt|key`（内部 CA，key root 0600）。

### 3.3 审计与告警

**`audit_logs`**（追加写，禁止更新/删除单条；仅保留清理批量删除）

| 列 | 类型 | 说明 |
|----|------|------|
| `id` | ID | 主键（UUID v7） |
| `ts` | BIGINT | 事件时间 |
| `host_id` | VARCHAR(64) NULL | 目标主机；系统级/全局事件可空或 `local` 视事件而定 |
| `actor_type` | VARCHAR(16) | `user`/`api_token`/`plugin`/`system` |
| `actor_id` | ID NULL | 用户/Token/插件 ID |
| `actor_name` | VARCHAR(128) | 展示快照 |
| `action` | VARCHAR(96) | 稳定动作名（如 `auth.login`、`sites.apply`、`files.write`、`hosts.enroll`） |
| `resource_type` / `resource_id` | VARCHAR(64) / VARCHAR(255) NULL | 资源类型与 ID/路径摘要 |
| `result` | VARCHAR(16) | `success`/`failure`/`denied` |
| `error_code` | VARCHAR(64) NULL | 失败错误码 |
| `source_ip` | VARCHAR(64) NULL | 来源 IP（可信代理配置下取可信跳） |
| `request_id` / `job_id` | VARCHAR(64) / ID NULL | 关联请求/任务 |
| `detail_json` | TEXT NULL | 脱敏后的上下文 |

索引：`idx_audit_logs_ts(ts)`、`idx_audit_logs_host_ts(host_id, ts)`、`idx_audit_logs_actor(actor_id, ts)`、`idx_audit_logs_action(action, ts)`、`idx_audit_logs_resource(resource_type, resource_id, ts)`、`idx_audit_logs_request(request_id)`。

**`alert_channels`**：`id`、`name`（唯一）、`kind`（`smtp`/`webhook`）、`config_json`（非敏感配置）、`config_secret_id` NULL、`enabled`、`created_at`、`updated_at`。

**`alert_rules`**：`id`、`name`、`kind`（`metric_threshold`/`event`/`cert_expiry`/`agent_offline`）、`host_selector_json`（`{"type":"all"}` / `{"type":"host","id":"..."}` / `{"type":"group","id":"..."}`；v0.1 默认 host=`local`）、`target_json`（指标/比较符/阈值/窗口、事件类型、证书天数、离线秒数等）、`severity`、`channel_ids_json`、`cooldown_secs`、`enabled`、`created_by`、`created_at`、`updated_at`。索引：`idx_alert_rules_enabled(enabled)`。

**`alert_events`**：`id`、`rule_id` NULL、`host_id` VARCHAR(64) NULL（全局事件可空）、`fingerprint`（`hash(rule_id + host_id + target)`，主机维度必须纳入）、`severity`、`status`（`active`/`resolved`/`acknowledged`）、`title`、`summary`、`detail_json` NULL、`started_at`、`resolved_at` NULL、`last_notified_at` NULL、`notify_count`。索引：`idx_alert_events_status_started(status, started_at)`、`idx_alert_events_fingerprint(fingerprint, started_at)`、`idx_alert_events_host(host_id, started_at)`。

**`alert_deliveries`**：`id`、`event_id`（FK CASCADE）、`channel_id`（FK RESTRICT）、`status`（`pending`/`success`/`failed`）、`attempt`、`response_code` NULL、`error_message` NULL（脱敏截断）、`created_at`、`finished_at` NULL。

**`access_events`**（设备/登录监视事件，少量 SQL 日志；N1）

| 列 | 类型 | 说明 |
|----|------|------|
| `id` | ID | 主键（面板事件 UUID v7；SSH 事件为事件内容 SHA-256 十六进制去重键） |
| `ts` | BIGINT | 事件时间（毫秒 UTC） |
| `host_id` | VARCHAR(64) | 目标主机（v0.1 `local`） |
| `kind` | VARCHAR(32) | `panel_login`/`panel_logout`/`panel_login_failed`/`panel_setup`/`ssh_login`/`ssh_login_failed` |
| `username` | VARCHAR(128) NULL | 尝试/成功登录用户名 |
| `source_ip` / `source_port` | VARCHAR(64) / BIGINT NULL | 来源 IP/端口 |
| `target` | VARCHAR(255) NULL | `web` 或 `ssh` |
| `result` | VARCHAR(16) | `success`/`failure` |
| `session_ref` / `request_id` | VARCHAR(128) / VARCHAR(64) NULL | 面板会话或请求关联 |
| `detail_json` | TEXT NULL | 脱敏摘要（如认证方式/失败原因；不含密码/Token） |

索引：`idx_access_events_ts(ts)`、`idx_access_events_host_kind_ts(host_id, kind, ts)`。默认保留 90 天（`retention.access_event_days`），按 `ts` 分批删除；不存储原始日志正文。

### 3.4 任务与日志

**`jobs`**

| 列 | 类型 | 说明 |
|----|------|------|
| `id` | ID | 主键 |
| `host_id` | VARCHAR(64) | 目标主机（`NOT NULL`；v0.1 为 `local`；纯全局任务归属控制面主机 `local` 并在 `kind` 中区分） |
| `kind` | VARCHAR(64) | 如 `sites.apply`、`apps.install`、`databases.install`、`pkg.install`、`hosts.agent_upgrade` |
| `target_type` / `target_id` | VARCHAR(64) / VARCHAR(255) NULL | 目标资源 |
| `status` | VARCHAR(16) | `queued`/`running`/`reconciling`/`cancelling`/`succeeded`/`failed`/`cancelled` |
| `attempt` | INTEGER | 尝试次数 |
| `operation_id` | ID NULL | 当前执行的操作 ID（远程围栏/对账） |
| `fencing_token` | VARCHAR(64) NULL | 单调/随机高熵围栏令牌（旧 token 被 Agent 拒绝） |
| `progress` | INTEGER NULL | 0–100 或 NULL |
| `message` | TEXT NULL | 当前步骤摘要（非敏感） |
| `params_json` | TEXT | 脱敏展示参数；敏感值仅存 secret 引用 |
| `result_json` / `error_json` | TEXT NULL | 结果摘要 / 结构化错误（脱敏） |
| `created_by` | ID NULL | 用户 ID（系统/调度任务可空） |
| `idempotency_key` | VARCHAR(128) NULL | 幂等键 |
| `created_at` / `started_at` / `finished_at` | BIGINT | 时间 |
| `lease_expires_at` | BIGINT NULL | 运行租约/对账截止 |
| `cancel_requested_at` | BIGINT NULL | 取消请求时间 |

索引：`idx_jobs_status_created(status, created_at)`、`idx_jobs_host_status(host_id, status)`、`idx_jobs_target(host_id, target_type, target_id, created_at)`、`idx_jobs_created_at(created_at)`。

**`job_logs`**：`job_id`（FK CASCADE）、`seq`、`ts`、`stream`（`stdout`/`stderr`/`system`）、`line`（≤ 4 KiB/行）；主键 `(job_id, seq)`。保留 14 天，单 Job ≤ 2 MiB/5000 行；步骤信息以 `stream=system` 的结构化行或 SSE payload 的 `step` 字段记录，不单设 `job_steps` 表。

**Agent 操作日志**（不在元数据库）：`/var/lib/rspanel/agent/operations/<operation_id>.json`（root 0600，有限保留），记录 `operation_id/job_id/host_id/method/params_hash/state(started|succeeded|failed)/started_at/deadline/result_summary`，用于重连对账与崩溃恢复（[multi-host.md](multi-host.md) §7）。

### 3.5 主机指标

**`metric_rollups`**：`host_id`、`metric`、`dimension`（如设备/核心，默认空串）、`bucket_ms`（60000 或 300000）、`ts`（桶起始毫秒）、`count`、`avg`、`min`、`max`、`last`（浮点）；主键 `(host_id, metric, dimension, bucket_ms, ts)`；索引 `idx_metric_rollups_ts(ts)`。保留：1m 粒度 7 天，5m 粒度 30 天。

**指标语义与聚合规范**（避免把计数器当 gauge 求平均）：

| 类别 | 示例指标 | 入库/聚合语义 | 跨维度/跨主机聚合 |
|------|----------|---------------|-------------------|
| gauge（使用率/负载/字节数） | `cpu.usage_pct`、`cpu.core_usage_pct`、`mem.used_bytes`、`load.1m/5m/15m`、`disk.used_bytes` | 桶内 `avg/min/max/last`；查询展示 `avg` 或 `last` | 百分比/负载按加权平均（CPU 按核数权重）或约定 avg；容量/字节数用 `sum`（`mem.used_bytes` 跨主机 sum） |
| rate（速率，Agent/Server 差分后入库） | `net.rx_rate_bps`、`net.tx_rate_bps`、`disk.read_rate_bps`、`disk.write_rate_bps` | 桶内 `avg/min/max/last`；跨桶平均 | 网络/磁盘吞吐跨主机/接口 `sum`；峰值用 `max` |
| counter（累计计数器，不直接入 rollups） | 原始 `/proc/net/dev` 收发包字节、`/proc/diskstats` 扇区数 | 仅在实时快照中保留累计值/总量；入库前转 rate | 不对累计值求 avg/sum（由 rate 聚合） |
| status/count | 进程数、文件系统使用率、服务状态 | 按采样/状态快照 | 进程数 sum；使用率 avg/max |

指标名统一 snake_case 带单位后缀；v0.1 核心集合：`cpu.usage_pct`、`cpu.core_usage_pct`、`mem.total_bytes`、`mem.used_bytes`、`mem.available_bytes`、`swap.used_bytes`、`load.1m/5m/15m`、`disk.used_bytes`、`disk.read_rate_bps`、`disk.write_rate_bps`、`net.rx_rate_bps`、`net.tx_rate_bps`。

### 3.6 站点与证书

**`sites`**：`id`、`host_id`（NOT NULL）、`name`、`kind`（`static`/`proxy`）、`domains_json`、`listen_port`、`root_path` NULL（仅该主机上的期望路径声明）、`upstream_json` NULL、`extra_json` NULL、`certificate_id` NULL（FK SET NULL，须与 `host_id` 一致）、`ssl_enabled`、`enabled`、`desired_version`、`observed_version` NULL、`observed_hash` NULL、`status`（`pending`/`synced`/`error`/`disabled`/`drifted`）、`last_error` NULL、`created_at`、`updated_at`、`version`。唯一：`uq_sites_host_name(host_id, name)`；索引 `idx_sites_host(host_id)`。域名+端口冲突校验在同一 `host_id` 内强制；跨主机默认允许并给软提示（全局负载均衡由用户自行协调）。

**`certificates`**：`id`、`host_id`（NOT NULL）、`name`、`domains_json`、`source`（`upload`/`acme`）、`issuer` NULL、`not_before`/`not_after` NULL、`key_secret_id` NULL（可选：私钥加密备份/导出引用；宿主证书文件事实源由 Agent 持有，不存路径）、`acme_config_json` NULL、`auto_renew`、`status`（`valid`/`expiring`/`expired`/`error`）、`observed_json` NULL（Agent 回传的受管相对部署信息/指纹/路径只读摘要）、`created_at`、`updated_at`。唯一 `uq_certificates_host_name(host_id, name)`；索引 `idx_certificates_host(host_id)`。证书文件由 Agent 放在自身配置的 `cert_dir/<cert_id>/`，控制面不保存绝对路径。

**`site_versions`**（迁移 `0003_sites_certs`）：`id`、`site_id`、`version`（同站点唯一递增）、`config_hash`、`spec_json`（期望 SiteSpec）、`action`（`create`/`update`/`reapply`/`rollback`）、`created_by`、`created_at`。保留版本快照供回滚与审计。

**`site_states`**：`site_id`（主键）、`certificate_id` NULL、`options_json`、`desired_config_hash` NULL、`observed_config_hash` NULL、`drift`、`updated_at`。存放站点期望/观察哈希、TLS 证书绑定与受控选项；宿主配置文件与备份仍由 Agent 持有。

### 3.7 数据库实例

**`database_instances`**：`id`、`host_id`（NOT NULL，执行/托管节点）、`engine`（`mysql`/`mariadb`/`postgresql`/`redis`）、`version`、`name`、`listen_host`（数据库监听/连接地址，默认 `127.0.0.1`；避免与节点 `host_id` 歧义）、`port`、`service_name`、`managed`（`panel`/`existing`）、`status`、`admin_user`、`admin_secret_id`、`config_json`、`observed_json` NULL（数据目录/版本/状态只读摘要，由 Agent 回传）、`last_checked_at`、`last_error`、`created_at`、`updated_at`、`version`。唯一 `uq_database_instances_host_engine_port(host_id, engine, port)`。

**`database_accounts`**（迁移 `0006_database_accounts.sql`）：`id`、`instance_id`（逻辑级联删除）、`username`、`kind`（`database`/`user`）、`database_name` NULL、`privileges_json` NULL（用户行存 `{"host":"localhost","grants":[{"database":"app","privileges":["SELECT"]}]}`）、`secret_id` NULL（用户密码密文引用，AAD=`database_account:<instance_id>:<account_id>`）、`created_at`；索引 `(instance_id, kind)`。实例管理员密码存 `secrets`（AAD=`database_instance:<instance_id>:admin`），实例行只存 `admin_secret_id`。

### 3.8 容器、应用与栈

**`app_stacks`**：`id`、`host_id`（NOT NULL）、`name`、`compose_project`（`rp_<id>`）、`source`（`template`/`custom`）、`source_id` NULL、`source_snapshot_id` NULL、`app_template_id` NULL、`app_template_version` NULL、`template_manifest_sha256` NULL、`template_compose_sha256` NULL、`source_commit` NULL、`compose_yaml` NULL（仅 `custom` 自定义栈保存原始 Compose 文档，受校验约束，不含 secret）、`status`（`installing`/`running`/`degraded`/`stopped`/`upgrading`/`applying`/`stopping`/`failed`/`error`）、`compose_hash` NULL、`health_status` NULL、`last_error` NULL、`observed_json` NULL（受管状态只读摘要；工作目录由 Agent 解析，入库前剥离 `work_dir`/`backup_path`）、`created_by`、`created_at`、`updated_at`、`version`。唯一 `uq_app_stacks_host_name(host_id, name)`；索引 `idx_app_stacks_host(host_id)`。安装必须固定引用 `source_snapshot_id` 与模板哈希，不从移动分支直接读取（迁移 `0005_app_stacks.sql` 扩展列）。

**`app_stack_variables`**（迁移 `0005_app_stacks.sql`）：`stack_id`、`var_key`（逻辑代码中为变量 key）、`value_json` NULL（非敏感归一化值）或 `secret_id` NULL（`secrets` 引用，AAD=`app_stack:<stack_id>:<var_key>`）、`updated_at`；主键 `(stack_id, var_key)`；索引 `idx_app_stack_variables_stack(stack_id)`。删除 stack 时由服务端级联清理变量行与 secret 密文行。

**`idempotency_keys`**（迁移 `0007_idempotency_keys.sql`）：`user_id`、`host_id`（默认 `''`）、`scope`（`<METHOD> <path?query>`，过长时规范为 `sha256:<hex>`）、`idem_key`、`request_hash`（方法+作用域+请求体 SHA-256）、`status_code` NULL、`response_body` NULL（base64）、`content_type` NULL、`location` NULL、`created_at`、`expires_at`；主键 `(user_id, host_id, scope, idem_key)`；索引 `expires_at`。24 小时内同键同请求重放首次响应（`Idempotency-Replayed: true`），不同请求体返回 `409 idempotency_conflict`，5xx 不缓存；后台保留清理随 `run_retention_cleanup` 删除过期行。

**`schema_migrations`**：`version`（主键）、`applied_at`；每个迁移只执行一次；SQLite/PostgreSQL 将单个迁移的 DDL 与版本登记放在同一事务内原子提交，避免中断启动留下半迁移状态（MySQL DDL 隐式提交，顺序执行后登记版本）。旧库首次升级时若检测到 `users` 表已存在则自动标记 0001–0004 已应用，再依次执行 0005+（当前至 0007）；新库按版本执行全部迁移（详见迁移入口 `Store::migrate`）。

**`app_sources`**（ADR-0014 / ISSUE-045）：`id`、`name`、`kind`（`official`/`custom`）、`url`、`git_ref` NULL、`trust_mode`（`pinned_key`/`tofu`/`allow_unsigned`）、`pinned_fingerprint` NULL、`pending_fingerprint` NULL、`auth_secret_id` NULL（私有源 HTTPS 凭据引用）、`enabled`、`auto_sync`、`sync_interval_hours`、`last_sync_at` NULL、`last_commit` NULL、`last_index_sha256` NULL、`last_error` NULL、`created_by` NULL、`created_at`、`updated_at`、`version`。唯一 `uq_app_sources_kind_url_ref(kind, url, git_ref)`。

**`app_source_snapshots`**（ADR-0014 / ISSUE-045）：`id`、`source_id`（FK CASCADE）、`commit_sha`、`index_sha256`、`store_meta_json`、`signature_status`（`verified`/`awaiting_trust`/`unsigned`/`invalid`）、`trusted_fingerprint` NULL、`status`（`active`/`superseded`/`awaiting_trust`/`failed`）、`error` NULL、`fetched_at`、`activated_at` NULL。索引 `(source_id, status)`；同一源最多一个 `active` 快照，事务内切换并保留旧快照供回滚/已安装引用。

**`app_catalog_cache`**（ADR-0014 / ISSUE-045）：`snapshot_id`（PK 之一）、`source_id`、`app_id`、`version`、`name`、`summary` NULL、`categories_json`、`icon_path` NULL、`manifest_json`、`manifest_sha256`、`compose_sha256`、`min_rspanel_version`、`deprecated`、`signature_status`、`synced_at`；主键 `(snapshot_id, app_id, version)`；索引 `(source_id, app_id)`。模板文件缓存位于 server 自有目录 `/var/lib/rspanel/server/appstore/snapshots/<snapshot_id>/`（0700），不写宿主受管目录。

### 3.9 插件

**`plugins`**：`id`（插件 ID，如 `com.example.hello`）、`name`、`version`、`manifest_json`（序列化 `PluginManifest`）、`package_hash`（规范化内容 `sha256:<hex>`）、`signature_status`（`verified`/`unsigned`/`invalid`）、`status`（`installed`/`enabled`/`disabled`/`error`）、`installed_at`、`updated_at`、`enabled_at` NULL、`last_error` NULL、`source`（`upload`/`repository`）；包文件位于 `[plugin] root`（默认 `/var/lib/rspanel/plugins/<id>/<version>/`，0700/0600）。

**`plugin_permissions`**：`plugin_id`（FK CASCADE）、`permission`（规范字符串：`kv`、`notify`、`log`、`http:<origin>`、`http:*`、`capability:<capability-id>@<scope>`，如 `capability:host.metrics.read@all` / `capability:containers.read@host:<id>`）、`granted_by`、`granted_at`；主键 `(plugin_id, permission)`。

**`plugin_kv`**：实际列名 `plugin_id`、`kv_key`（VARCHAR(255)）、`value_json`（字符串值文本）、`updated_at`；主键 `(plugin_id, kv_key)`；配额 1 MiB / 10k 键，写入时校验。

### 3.10 计划任务与备份（v0.2 预留）

- **`cron_jobs`**：`id`、`host_id`（NOT NULL，目标主机；面板级动作可用 `local`）、`name`、`schedule`、`timezone`、`kind`（`panel_action`）、`payload_json`、`enabled`、`last_run_at`、`next_run_at`、`created_by`、`created_at`、`updated_at`。
- **`backup_policies`**：`id`、`host_id`、`name`、`target_type`（`site`/`database`/`stack`/`panel_config`）、`target_id`、`schedule_cron`、`timezone`、`storage_id`、`retention_json`、`enabled`、`created_at`、`updated_at`。
- **`backup_storages`**：`id`、`name`、`kind`（`local`/`s3`/`webdav`）、`config_json`、`secret_id`、`status`、`updated_at`（全局存储可被多主机策略使用）。
- **`backup_records`**：`id`、`host_id`、`policy_id` NULL、`job_id`、`status`、`size_bytes`、`checksum`、`artifact_path`/`object_key`、`started_at`、`finished_at`、`error_message`。

v0.1 不创建以上表（详见 [scheduler-backup.md](modules/scheduler-backup.md)）。

## 4. 索引与保留策略

| 数据 | 保留策略 | 清理方式 |
|------|----------|----------|
| `sessions` | 过期/撤销后保留 7 天 | 定时分批删除 |
| `audit_logs` | 默认 180 天（可配置，最小 7 天） | 按 `ts` 分批删除；支持导出后清理 |
| `jobs` | 终态默认 30 天 | 级联删除 `job_logs`；运行中/`reconciling` 不清理 |
| `job_logs` | 14 天；单 Job ≤ 2 MiB/5000 行 | 随 Job/定时清理 |
| `access_events` | 默认 90 天（可配置） | 按 `ts` 分批删除 |
| `metric_rollups` | 1m 粒度 7 天，5m 粒度 30 天 | 分批删除 |
| `alert_events`/`alert_deliveries` | 90 天 | 分批删除 |
| `idempotency_keys` | 24 小时 | 定时清理 |
| `host_enrollment_tokens` | 过期/使用后保留 7 天 | 定时清理 |
| `host_revoked_certificates` | 保留至证书自然过期 + 7 天 | 定时清理 |
| 插件 KV | 每插件默认 1 MiB / 10k 键 | 卸载清理或保留 |

清理任务单批上限（如 1000 行）并带间隔，避免 SQLite 长写锁与 IO 峰值。

## 5. 迁移策略

- **迁移目录**：`crates/rspanel-storage/migrations/{sqlite,postgres,mysql}/NNNN_<name>.sql`；每个后端独立维护；逻辑变更同一 PR 覆盖三套（若该后端启用）。
- **工具**：`sqlx::migrate!` 在 server 启动时自动执行（可配置 `run_migrations=false` 仅检查）；迁移记录于 `_sqlx_migrations`。
- **兼容规则**：迁移只增不破坏；删除/重命名列采用“扩展-迁移-收缩”多版本流程；大表回填分批并在后台任务执行。
- **方言差异**：不要求三套 DDL 字面一致。例如：MySQL 8 不支持 `CREATE INDEX IF NOT EXISTS`，MySQL 迁移直接使用普通 `CREATE INDEX`（由 `_sqlx_migrations` 版本表保证只执行一次）；SQLite/PostgreSQL 可按需使用 `IF NOT EXISTS`。SQLite 重建表改唯一约束需遵循其 ALTER 限制（建新表→复制→rename 或按 SQLite 支持范围），不要假设与 PG/MySQL 相同语法。
- **主机作用域迁移（M7 基础）**：创建 `hosts`（插入 `local`）与主机相关表 → 为所有宿主作用域表新增可空 `host_id` → 回填 `'local'` → 改 NOT NULL + 外键/索引 → 删除旧全局唯一约束并建立按主机复合唯一（SQLite 在新表阶段一次完成）。迁移必须从空库与 v0.1 schema 快照升级测试，且 v0.1 代码可在新 schema 上运行一个版本周期。
- **测试**：CI 对三后端运行“空库→最新”与“上一版本→最新”迁移测试；迁移不可重复执行失败（由版本表保证）。

## 6. 数据一致性与并发

- 写操作使用短事务；跨聚合最终一致通过 Job/事件补偿；审计关键写与业务变更同事务或严格顺序。
- 幂等：Job 创建使用 `idempotency_keys` 唯一约束（含 host_id）；重复请求返回原 Job；资源创建使用唯一约束兜底（`sites(host_id,name)` 等）。
- 计数/汇总使用原子递增或事务更新，避免丢失更新。
- 权限/角色/主机范围/插件授权变更立即失效相关鉴权缓存（v0.1 每请求加载或短 TTL 缓存 + 版本失效）。
- 多实例限制：v0.1 及多机基础阶段仅支持单 server 实例（启动时以数据库/文件锁阻止多实例）；不承诺多写并发；多控制面 HA 需新 ADR。
- Host 退役/删除：`hosts` 行不物理删除（保留审计/历史）；资源表 FK `RESTRICT` 或应用层要求先迁移/清理；离线/禁用/退役主机的操作返回 `host_offline`/`host_disabled`。
