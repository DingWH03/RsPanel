# rspanel 数据模型

本文定义 `rspanel-server` 元数据库的逻辑模型、字段约定、索引/保留策略、迁移规则与 SQLite/PostgreSQL/MySQL 映射。宿主实际状态（Nginx 配置、systemd 单元、Docker 资源等）不在本模型中，由 Agent 侧实际状态与模块文档描述。

> 当前为设计基线；M1 落地 `crates/rspanel-storage/migrations/{sqlite,postgres,mysql}/` 与 `schema.rs`，实现时如调整字段需同步更新本文（迁移与文档同 PR）。

## 1. 通用约定

| 项 | 约定 |
|----|------|
| 主键 | `id TEXT/CHAR(36)`，UUID v7 小写字符串（时间有序，利于范围查询与索引局部性）；连接表可用复合主键 |
| 时间 | `INTEGER/BIGINT` UTC epoch 毫秒；可空时间用 `NULL`；API 输出 RFC 3339 |
| 布尔 | 逻辑 `BOOLEAN`；SQLite `INTEGER CHECK (x IN (0,1))`，PostgreSQL `BOOLEAN`，MySQL `TINYINT(1)` |
| 枚举 | 存储稳定小写下划线字符串（如 `super_admin`、`running`），应用层枚举解析；数据库可加 CHECK（SQLite/PostgreSQL），MySQL 用 VARCHAR + 应用校验 |
| JSON | 逻辑 JSON 对象/数组；三种后端统一存为 `TEXT`（UTF-8 JSON 字符串，应用层 serde 校验）；避免依赖方言 JSON 函数 |
| 金额/大小 | 字节数用 `BIGINT`；进度用 0–100 整数或 `NULL` |
| 命名 | 表名/列名 `snake_case`；索引 `idx_<table>_<cols>`；唯一索引 `uq_<table>_<cols>` |
| 敏感数据 | 不存明文密码/token/私钥；存 `*_secret_id` 引用或密文列（`ciphertext BLOB/TEXT`、`nonce`、`key_version`、`aad`） |
| 外键 | 逻辑外键；SQLite 开启 `PRAGMA foreign_keys=ON`，PG/MySQL 使用 InnoDB/约束；删除策略在字段说明中标注（RESTRICT/CASCADE/SET NULL） |
| 乐观并发 | 需要并发保护的表带 `version INTEGER NOT NULL DEFAULT 1`（如 `sites`、`database_instances`、用户/角色） |
| 字符串长度 | 用户名/名称等限制在应用层（如 ≤ 64 字符），DB 用 `VARCHAR(255)`/`TEXT` 兼容 |

### 1.1 类型映射

| 逻辑类型 | SQLite | PostgreSQL | MySQL (8+) |
|----------|--------|------------|------------|
| ID / UUID 字符串 | `TEXT` | `CHAR(36)` | `CHAR(36)` |
| 时间戳 ms | `INTEGER` | `BIGINT` | `BIGINT` |
| 布尔 | `INTEGER`（CHECK 0/1） | `BOOLEAN` | `TINYINT(1)` |
| 整数 | `INTEGER` | `INTEGER` / `BIGINT` | `INT` / `BIGINT` |
| 大文本/JSON | `TEXT` | `TEXT` | `LONGTEXT`/`TEXT` |
| 二进制密文 | `BLOB` | `BYTEA` | `LONGBLOB`/`VARBINARY` |
| 自动时间列 | 应用写入（不用触发器） | 应用写入 | 应用写入 |

> 迁移/运行时避免依赖方言特有语法（如 `ON CONFLICT` 之外的 upsert 差异、`RETURNING` 差异）；仓储层按后端实现必要 SQL，优先显式事务内先查后写或标准 SQL。

## 2. 实体关系概览

```mermaid
erDiagram
    users ||--o{ user_roles : has
    roles ||--o{ user_roles : assigned
    users ||--o{ sessions : owns
    users ||--o{ api_tokens : owns
    users ||--o{ audit_logs : acts
    users ||--o{ jobs : creates
    users ||--o{ alert_rules : creates

    alert_rules ||--o{ alert_events : triggers
    alert_events ||--o{ alert_deliveries : notifies
    alert_channels ||--o{ alert_deliveries : sends

    sites ||--o{ certificates : uses
    plugins ||--o{ plugin_permissions : granted
    plugins ||--o{ plugin_kv : stores
    database_instances ||--o{ database_accounts : contains
    app_stacks ||--o{ app_stack_variables : has
```

## 3. 表清单与字段

### 3.1 身份、权限与会话

**`users`**

| 列 | 类型 | 说明 |
|----|------|------|
| `id` | ID | 主键 |
| `username` | VARCHAR(64) | 唯一（不区分大小写规则由应用规范化：统一小写存储/校验） |
| `display_name` | VARCHAR(128) | 展示名 |
| `email` | VARCHAR(255) NULL | 可选，用于告警/通知 |
| `password_hash` | TEXT | Argon2id PHC 字符串 |
| `status` | VARCHAR(16) | `active` / `disabled` / `locked` |
| `totp_enabled` | BOOL | 是否启用 TOTP |
| `totp_secret_secret_id` | ID NULL | 加密 TOTP secret 的引用（`secrets.id`） |
| `totp_last_used_step` | BIGINT NULL | 防重放时间步 |
| `recovery_codes_hash` | TEXT NULL | JSON 数组（Argon2id 哈希的恢复码） |
| `failed_login_count` | INTEGER | 连续失败计数（可重建的辅助字段） |
| `locked_until` | BIGINT NULL | 临时锁定截止时间 |
| `last_login_at` | BIGINT NULL | 最近登录时间 |
| `created_at` / `updated_at` | BIGINT | 创建/更新时间 |
| `version` | INTEGER | 乐观锁 |

索引：`uq_users_username(username)`。

**`roles`**

| 列 | 类型 | 说明 |
|----|------|------|
| `id` | ID | 主键 |
| `name` | VARCHAR(64) | 唯一；内置 `super_admin` / `operator` / `viewer` |
| `description` | TEXT | 描述 |
| `built_in` | BOOL | 内置角色不可删除；可修改描述但权限不可改（见 users-rbac） |
| `permissions_json` | TEXT | 权限字符串数组（如 `["host:read","sites:manage"]`；`*` 表示全部） |
| `created_at` / `updated_at` | BIGINT | 时间 |
| `version` | INTEGER | 乐观锁 |

索引：`uq_roles_name(name)`。

**`user_roles`**：`user_id`（FK，CASCADE）、`role_id`（FK，RESTRICT）、`created_at`；主键 `(user_id, role_id)`；索引 `idx_user_roles_role_id(role_id)`。

**`sessions`**

| 列 | 类型 | 说明 |
|----|------|------|
| `id` | ID | 主键 |
| `user_id` | ID | FK → users（CASCADE） |
| `token_hash` | TEXT | 会话 token 的 SHA-256（唯一） |
| `csrf_hash` | TEXT | CSRF token 哈希（与 Cookie/会话绑定） |
| `created_at` / `last_seen_at` / `expires_at` | BIGINT | 会话时间；`expires_at` 为绝对过期 |
| `idle_expires_at` | BIGINT | 空闲过期时间（滑动更新） |
| `ip` / `user_agent` | VARCHAR(64) / TEXT | 来源信息（截断） |
| `revoked_at` | BIGINT NULL | 撤销时间 |

索引：`uq_sessions_token_hash`、`idx_sessions_user_id(user_id)`、`idx_sessions_expires_at(expires_at)`。

**`api_tokens`**

| 列 | 类型 | 说明 |
|----|------|------|
| `id` | ID | 主键（同时作为 token 的 `token_id` 前缀） |
| `user_id` | ID | FK → users（CASCADE） |
| `name` | VARCHAR(128) | 名称 |
| `token_hash` | TEXT | secret 哈希（唯一） |
| `scopes_json` | TEXT | 权限 scope 子集（不能超出用户角色权限，运行时取交集） |
| `created_at` / `last_used_at` / `expires_at` / `revoked_at` | BIGINT | 时间（可空） |

索引：`uq_api_tokens_token_hash`、`idx_api_tokens_user_id(user_id)`。

### 3.2 系统设置、密钥与初始化

**`settings`**：`key VARCHAR(128)` 主键、`value_json TEXT`、`updated_at BIGINT`、`updated_by ID NULL`。存放非敏感全局设置（站点名、默认端口策略、保留期、告警开关等）。敏感值禁止放此表。

**`secrets`**（信封加密的密文仓）

| 列 | 类型 | 说明 |
|----|------|------|
| `id` | ID | 主键（被其他表的 `*_secret_id` 引用） |
| `name` | VARCHAR(255) | 用途说明/可检索名（非敏感） |
| `kind` | VARCHAR(32) | `password` / `private_key` / `api_token` / `totp` / `generic` |
| `ciphertext` | BLOB/TEXT | XChaCha20-Poly1305 密文（Base64 或原始字节，按后端映射） |
| `nonce` | BLOB/VARCHAR(64) | 24 字节 nonce（Base64/原始） |
| `key_version` | INTEGER | 主密钥版本（轮换用） |
| `aad` | TEXT | 关联数据（如 `secret:<id>:<kind>`，绑定用途防替换） |
| `created_at` / `updated_at` | BIGINT | 时间 |
| `created_by` | ID NULL | 创建者 |

索引：`idx_secrets_kind(kind)`（一般按 ID 直接引用）。主密钥文件 `/var/lib/rspanel/server/master.key`（32 字节，0600 `rspanel`）；轮换流程见 [security-model.md](security-model.md)。

**`bootstrap_state`**（单行或 KV）：记录 `initialized_at`、`setup_token_hash`、`setup_token_expires_at`、`setup_token_used_at`（也可存于 `settings` 的保留键，但独立表更清晰）。`rspanel-ctl setup-token` 写入；初始化完成后清空 token 哈希。

**`idempotency_keys`**：`user_id`、`scope`（路由标识）、`key` 复合唯一；`request_hash`、`job_id`/`response_json`、`created_at`、`expires_at`；定时清理过期项（默认保留 24 小时）。

### 3.3 审计与告警

**`audit_logs`**（追加写，禁止更新/删除单条；仅按保留策略批量清理）

| 列 | 类型 | 说明 |
|----|------|------|
| `id` | ID | 主键（UUID v7，按时间有序） |
| `ts` | BIGINT | 事件时间 |
| `actor_type` | VARCHAR(16) | `user` / `api_token` / `plugin` / `system` |
| `actor_id` | ID NULL | 用户/Token/插件 ID（系统事件可空） |
| `actor_name` | VARCHAR(128) | 展示用快照（用户名或 token 名） |
| `action` | VARCHAR(96) | 稳定动作名，如 `auth.login`、`sites.apply`、`files.write` |
| `resource_type` | VARCHAR(64) | `site` / `file` / `container` / `user` ... |
| `resource_id` | VARCHAR(255) NULL | 资源 ID 或路径/名称摘要 |
| `result` | VARCHAR(16) | `success` / `failure` / `denied` |
| `error_code` | VARCHAR(64) NULL | 失败错误码 |
| `source_ip` | VARCHAR(64) NULL | 来源 IP（可信代理配置后取 XFF 最右可信跳） |
| `request_id` | VARCHAR(64) NULL | 关联请求 |
| `job_id` | ID NULL | 关联 Job |
| `detail_json` | TEXT NULL | 脱敏后的上下文（参数摘要、变更前后摘要、目标路径等） |

索引：`idx_audit_logs_ts(ts)`、`idx_audit_logs_actor(actor_id, ts)`、`idx_audit_logs_action(action, ts)`、`idx_audit_logs_resource(resource_type, resource_id, ts)`、`idx_audit_logs_request(request_id)`。

**`alert_channels`**

| 列 | 类型 | 说明 |
|----|------|------|
| `id` | ID | 主键 |
| `name` | VARCHAR(128) | 唯一名称 |
| `kind` | VARCHAR(32) | `smtp` / `webhook` |
| `config_json` | TEXT | 非敏感配置（host/port/tls/from/to、webhook url/headers 键名等；URL 若含凭据放 secrets） |
| `config_secret_id` | ID NULL | 敏感配置（SMTP 密码、Webhook secret/HMAC key）引用 |
| `enabled` | BOOL | 是否启用 |
| `created_at` / `updated_at` | BIGINT | 时间 |

**`alert_rules`**

| 列 | 类型 | 说明 |
|----|------|------|
| `id` | ID | 主键 |
| `name` | VARCHAR(128) | 名称 |
| `kind` | VARCHAR(32) | `metric_threshold` / `event` / `cert_expiry` / `agent_offline` |
| `target_json` | TEXT | 对象/条件（指标名、比较符、阈值、持续时间窗口；事件类型；证书天数等） |
| `severity` | VARCHAR(16) | `info` / `warning` / `critical` |
| `channel_ids_json` | TEXT | 通知通道 ID 数组 |
| `cooldown_secs` | INTEGER | 冷却/抑制时间 |
| `enabled` | BOOL | 启用 |
| `created_by` | ID NULL | 创建者 |
| `created_at` / `updated_at` | BIGINT | 时间 |

**`alert_events`**

| 列 | 类型 | 说明 |
|----|------|------|
| `id` | ID | 主键 |
| `rule_id` | ID NULL | 规则（可空：手工/系统事件） |
| `fingerprint` | VARCHAR(128) | 去重指纹（rule+target） |
| `severity` | VARCHAR(16) | 严重级别 |
| `status` | VARCHAR(16) | `active` / `resolved` / `acknowledged` |
| `title` / `summary` | TEXT | 展示内容（不含敏感信息） |
| `detail_json` | TEXT NULL | 指标值/资源引用等 |
| `started_at` / `resolved_at` / `last_notified_at` | BIGINT | 时间 |
| `notify_count` | INTEGER | 通知次数 |

索引：`idx_alert_events_status_started(status, started_at)`、`idx_alert_events_fingerprint(fingerprint, started_at)`。

**`alert_deliveries`**：`id`、`event_id`（FK CASCADE）、`channel_id`（FK RESTRICT）、`status`（`pending`/`success`/`failed`）、`attempt`、`response_code` NULL、`error_message` NULL（脱敏截断）、`created_at`、`finished_at` NULL。

### 3.4 任务与日志

**`jobs`**

| 列 | 类型 | 说明 |
|----|------|------|
| `id` | ID | 主键 |
| `kind` | VARCHAR(64) | 如 `sites.apply`、`apps.install`、`databases.install`、`pkg.install` |
| `target_type` / `target_id` | VARCHAR(64) / VARCHAR(255) NULL | 目标资源（如 `site` / `stack`） |
| `status` | VARCHAR(16) | `queued` / `running` / `cancelling` / `succeeded` / `failed` / `cancelled` |
| `attempt` | INTEGER | 尝试次数（重试生成新 attempt 或新 Job，按实现约定） |
| `progress` | INTEGER NULL | 0–100 或 NULL（不确定进度） |
| `message` | TEXT NULL | 当前步骤摘要（非敏感） |
| `params_json` | TEXT | 脱敏展示参数；敏感值使用 secret 引用或运行时注入 |
| `result_json` | TEXT NULL | 结果摘要（资源 ID/版本等） |
| `error_json` | TEXT NULL | 结构化错误（code/message/details 脱敏） |
| `created_by` | ID NULL | 用户 ID（系统/调度任务可空） |
| `idempotency_key` | VARCHAR(128) NULL | 幂等键 |
| `created_at` / `started_at` / `finished_at` | BIGINT | 时间 |
| `lease_expires_at` | BIGINT NULL | 运行租约（崩溃恢复用） |
| `cancel_requested_at` | BIGINT NULL | 取消请求时间 |

索引：`idx_jobs_status_created(status, created_at)`、`idx_jobs_target(target_type, target_id, created_at)`、`idx_jobs_created_at(created_at)`。

**`job_logs`**：`job_id`（FK CASCADE）、`seq`（INTEGER，任务内递增）、`ts`（BIGINT）、`stream`（`stdout`/`stderr`/`system`）、`line`（TEXT，截断 ≤ 4 KiB/行）；主键 `(job_id, seq)`。保留期 14 天，随 Job 清理。日志写入按批合并，上限 2 MiB/5000 行（超出截断并记录标记）。

### 3.5 主机与监控

**`hosts`**（v0.1 仅一行 `id='local'`，为多节点预留）：`id`、`name`、`transport`（`unix` / 未来 `mtls`）、`endpoint`（socket 路径，不暴露到前端）、`status`、`agent_version`、`protocol_version`、`os_info_json`、`last_seen_at`、`created_at`、`updated_at`。

**`metric_rollups`**：`host_id`、`metric`（如 `cpu.usage`、`mem.used_bytes`、`net.rx_bytes`）、`dimension`（如设备/核心，默认空串）、`bucket_ms`（60000 或 300000）、`ts`（桶起始时间）、`count`、`avg`、`min`、`max`、`last`（DOUBLE/REAL；SQLite `REAL`，PG `DOUBLE PRECISION`，MySQL `DOUBLE`）；主键 `(host_id, metric, dimension, bucket_ms, ts)`。索引：`idx_metric_rollups_ts(ts)`。保留：1m 粒度 7 天，5m 粒度 30 天（后台任务分批清理）。

### 3.6 站点与证书

**`sites`**

| 列 | 类型 | 说明 |
|----|------|------|
| `id` | ID | 主键 |
| `name` | VARCHAR(128) | 站点名（唯一） |
| `kind` | VARCHAR(16) | `static` / `proxy`（v0.1；PHP 等后续扩展） |
| `domains_json` | TEXT | 域名数组（至少 1 个；校验格式与唯一性） |
| `listen_port` | INTEGER | 监听端口（默认 80，TLS 时另有 443 约定） |
| `root_path` | TEXT NULL | 静态站点根目录（受管目录内） |
| `upstream_json` | TEXT NULL | 反代上游（`{scheme,host,port,path}` 或上游列表） |
| `extra_json` | TEXT NULL | 受控高级选项（gzip、超时、自定义头部白名单等） |
| `certificate_id` | ID NULL | 关联证书（FK SET NULL） |
| `ssl_enabled` | BOOL | 是否启用 TLS |
| `enabled` | BOOL | 是否启用 |
| `desired_version` | INTEGER | 期望配置版本（每次 apply +1） |
| `observed_version` | INTEGER NULL | Agent 确认的已应用版本 |
| `observed_hash` | VARCHAR(64) NULL | 已应用配置内容哈希 |
| `status` | VARCHAR(16) | `pending` / `synced` / `error` / `disabled` / `drifted` |
| `last_error` | TEXT NULL | 最近错误摘要 |
| `created_at` / `updated_at` | BIGINT | 时间 |
| `version` | INTEGER | 乐观锁 |

索引：`uq_sites_name(name)`；域名唯一性由应用层校验（跨 JSON 查询不依赖方言）。

**`certificates`**

| 列 | 类型 | 说明 |
|----|------|------|
| `id` | ID | 主键 |
| `name` | VARCHAR(128) | 名称（唯一） |
| `domains_json` | TEXT | 覆盖域名数组 |
| `source` | VARCHAR(16) | `upload` / `acme` |
| `issuer` | VARCHAR(255) NULL | 签发者 |
| `not_before` / `not_after` | BIGINT NULL | 有效期 |
| `cert_path` / `key_path` | TEXT | 宿主证书/私钥路径（受管目录，如 `/etc/rspanel/certs/<id>/`） |
| `key_secret_id` | ID NULL | 若私钥同时存储于密钥仓（用于导出/备份加密）；或仅保留文件路径 |
| `acme_config_json` | TEXT NULL | ACME 账户/方法（HTTP-01）/自动续期配置 |
| `auto_renew` | BOOL | 是否自动续期 |
| `status` | VARCHAR(16) | `valid` / `expiring` / `expired` / `error` |
| `created_at` / `updated_at` | BIGINT | 时间 |

### 3.7 数据库实例

**`database_instances`**：`id`、`engine`（`mysql`/`mariadb`/`postgresql`/`redis`）、`version`、`name`、`host`（默认 `127.0.0.1`）、`port`、`data_dir`、`service_name`、`managed`（面板安装 vs 纳管已有）、`status`、`admin_user`、`admin_secret_id`（加密凭据引用）、`config_json`（非敏感配置/参数）、`last_checked_at`、`last_error`、`created_at`、`updated_at`、`version`。索引：`uq_database_instances_engine_port(engine, port)`。

**`database_accounts`**：`id`、`instance_id`（FK CASCADE）、`username`、`kind`（`database`/`user`）、`database_name` NULL、`privileges_json` NULL、`secret_id` NULL、`created_at`；索引 `(instance_id, kind)`。账号密码加密存 `secrets`，列表默认仅返回 `has_password`/掩码。

### 3.8 容器、应用与栈

**`app_stacks`**：`id`、`name`（唯一）、`compose_project`（如 `rp_<id>`）、`work_dir`（宿主受管目录）、`app_template_id` NULL、`app_template_version` NULL、`source`（`template`/`custom`）、`status`、`compose_hash`、`health_status` NULL、`last_error` NULL、`created_by`、`created_at`、`updated_at`、`version`。索引：`uq_app_stacks_name(name)`。

**`app_stack_variables`**：`stack_id`（FK CASCADE）、`key`、`value`（非敏感值）或 `secret_id`（敏感值引用）；主键 `(stack_id, key)`。敏感值不落明文。

**`app_catalog_cache`**（可选缓存）：`source_id`、`app_id`、`version`、`manifest_json`、`signature_status`、`synced_at`；主键 `(source_id, app_id, version)`。模板文件本体保存在文件目录（`/var/lib/rspanel/server/app-catalog/...`），DB 仅做索引/状态。

### 3.9 插件

**`plugins`**：`id`（插件 ID，如 `com.example.backup`）、`name`、`version`、`manifest_json`、`package_hash`（SHA-256）、`signature_status`（`verified`/`unsigned`/`invalid`）、`status`（`installed`/`enabled`/`disabled`/`error`）、`installed_at`、`updated_at`、`enabled_at` NULL、`last_error` NULL、`source`（`upload`/`repository`）。

**`plugin_permissions`**：`plugin_id`（FK CASCADE）、`permission`（如 `kv`、`http:https://api.example.com`、`capability:containers.read`）、`granted_by`、`granted_at`；主键 `(plugin_id, permission)`。

**`plugin_kv`**：`plugin_id`（FK CASCADE）、`key`（VARCHAR(255)）、`value_json`（TEXT，受大小限制）、`updated_at`；主键 `(plugin_id, key)`。

### 3.10 计划任务与备份（v0.2 预留）

- **`cron_jobs`**：`id`、`name`、`schedule`（5/6 段 cron 表达式，应用校验）、`kind`（`panel_action`/`command`）、`payload_json`、`enabled`、`timezone`、`last_run_at`、`next_run_at`、`created_by`、`created_at`、`updated_at`。
- **`backup_policies`**：`id`、`name`、`target_type`（`site`/`database`/`stack`/`config`）、`target_id`、`schedule_cron`、`storage_id`、`retention_json`、`enabled`、`created_at`、`updated_at`。
- **`backup_storages`**：`id`、`name`、`kind`（`local`/`s3`/`webdav`）、`config_json`、`secret_id`。
- **`backup_records`**：`id`、`policy_id` NULL、`job_id`、`status`、`size_bytes`、`checksum`、`artifact_path`/`object_key`、`started_at`、`finished_at`、`error_message`。

以上表在 v0.2 实现时创建迁移；v0.1 不建表，仅保留设计（详见 [scheduler-backup.md](modules/scheduler-backup.md)）。

## 4. 索引与保留策略

| 数据 | 保留策略 | 清理方式 |
|------|----------|----------|
| `sessions` | 过期/撤销后保留 7 天（审计需要时更长） | 后台定时分批删除 |
| `audit_logs` | 默认 180 天（可配置） | 按 `ts` 分批删除；支持导出后清理 |
| `jobs` | 终态默认 30 天（可配置） | 级联删除 `job_logs`；运行中不清理 |
| `job_logs` | 14 天；单 Job 上限 2 MiB/5000 行 | 随 Job/定时清理 |
| `metric_rollups` | 1m 粒度 7 天，5m 粒度 30 天 | 分批删除 |
| `alert_events`/`deliveries` | 90 天 | 分批删除 |
| `idempotency_keys` | 24 小时 | 定时清理 |
| 插件 KV | 插件配额（默认每插件 1 MiB / 10k 键） | 卸载清理或保留 |

所有清理任务单批上限（如 1000 行）并带间隔，避免 SQLite 长写锁与 IO 峰值。

## 5. 迁移策略

- **迁移目录**：`crates/rspanel-storage/migrations/{sqlite,postgres,mysql}/NNNN_<name>.sql`；每个后端独立维护，但逻辑变更必须同一 PR 同时覆盖三套（若该后端启用）。
- **工具**：`sqlx::migrate!` 在 server 启动时自动执行（可用配置关闭为仅检查）；迁移记录于 `_sqlx_migrations`。
- **兼容规则**：迁移只增不破坏（新增可空列/新表/索引用 `CREATE INDEX IF NOT EXISTS` 等）；删除/重命名列采用“扩展-迁移-收缩”多版本流程（先加新列并双写/回填，再切换读，最后在后续版本删除旧列）；大表回填分批并在迁移/后台任务中执行；SQLite 索引创建注意写锁时间。
- **测试**：CI 对三种后端运行迁移从空库到最新 + 从上一发布版本升级（SQLite 文件快照、PG/MySQL 容器）；迁移不可重复执行失败（幂等由 sqlx 版本表保证）。
- **回滚**：应用升级失败时恢复旧版本二进制；数据库迁移尽可能向后兼容，因此旧版本可在新 schema 上运行一个版本周期；破坏性收缩在后续版本执行。

## 6. 数据一致性约定

- 写操作使用短事务；跨聚合最终一致通过 Job/事件补偿；审计关键写与业务变更同事务或严格顺序。
- 幂等：Job 创建使用 `idempotency_keys` 唯一约束；重复请求返回原 Job；资源创建使用唯一约束兜底（`sites.name` 等）。
- 计数/汇总（如告警 `notify_count`）使用原子递增或事务更新，避免读改写丢失更新。
- 用户/角色/权限变更后立即失效相关鉴权缓存（v0.1 每请求加载权限或短 TTL 缓存 + 版本失效）。
- 多实例限制：v0.1 单 server 实例（启动时检查数据库锁/文件锁），不承诺多写并发；如未来支持多实例，需引入分布式锁与事件总线（见 ADR-0003）。
