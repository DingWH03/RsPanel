# 数据库管理模块（databases）

> 实现状态（v0.1.0 未发布）：已实现 MySQL/PostgreSQL/Redis 能力探测与 TCP 连通性测试；引擎安装 Job、已有实例纳管、启停/重启、数据库/用户/授权/回收/密码重置（MySQL/PostgreSQL）、Redis 信息与密码修改、凭据加密与审计揭示、三后端 `database_accounts` 迁移 0006、前端数据库管理页面；已通过 crate 单测与服务端假 Agent 集成测试，剩余真实 MariaDB/PostgreSQL/Redis 三发行版环境端到端验收记录（归入 ISSUE-024）。

## 1. 职责与边界

- Agent 侧 `rspanel-database`：在宿主机上安装/纳管 MySQL（MariaDB）、PostgreSQL、Redis 实例；控制服务启停/重启；创建/删除数据库与账号、授权；测试连通性；读取实例状态/版本。
- Server 侧：`database_instances`/`database_accounts` 登记与期望状态；凭据加密存储与脱敏展示；Job 编排；RBAC 与审计。
- **v0.1 范围**：单机本机实例（systemd 服务方式安装/纳管），基本生命周期与账号/数据库/权限管理；不包含集群/主从/复制、慢查询分析、参数全量编辑、备份恢复（备份列入 v0.2，数据模型已预留）、Docker 部署数据库（可通过容器模块/应用模板实现，但不在本模块 v0.1 范围）。
- **主机作用域**：实例登记含 `host_id`（执行/托管节点）与 `listen_host`（数据库监听/连接地址，默认 `127.0.0.1`），不使用含糊的 `host` 字段；唯一约束 `(host_id, engine, port)`；数据目录/真实路径由 Agent 解析并在 `observed_json` 回传，控制面元数据不保存 `data_dir` 绝对路径；所有 API/RPC/审计/事件带 `host_id`。

## 2. 支持引擎与能力探测

| 引擎 | `engine` | 包/服务（按发行版适配） | 默认端口 | 版本探测 |
|------|----------|--------------------------|----------|----------|
| MySQL/MariaDB | `mysql` / `mariadb` | Debian/Ubuntu: `mariadb-server`（或 `mysql-server`）；Fedora/RHEL: `mariadb-server`/`mysql-server`；Arch: `mariadb`/`mysql` | 3306 | `mysqld --version` / 服务状态 |
| PostgreSQL | `postgresql` | Debian/Ubuntu: `postgresql`；Fedora/RHEL: `postgresql-server`；Arch: `postgresql` | 5432 | `psql --version`/`postgres --version` |
| Redis | `redis` | 各发行版 `redis` / `redis-server` | 6379 | `redis-server --version` |

- `databases.capabilities`：探测已安装引擎/版本/默认服务名/客户端工具（`mariadb`/`mysql`、`psql`、`redis-cli` 存在性）。
- 发行版差异封装在 `rspanel-pkg` 与引擎适配器：不假设服务名/配置路径完全一致，优先调用发行版提供的管理工具（如 `mariadb-install-db`、`postgresql-setup --initdb`、`pg_createcluster` 可用时），否则回退到标准初始化命令。
- **安装**：通过 Job（`databases.install`）调用 `rspanel-pkg` 安装对应包并初始化/启动服务；失败输出日志并保持系统可清理；不覆盖已有数据目录；若检测到已有实例，提示纳管而非重复安装。

## 3. 实例模型与生命周期

### 3.1 数据模型

- `database_instances`：`id`、`host_id`（执行/托管节点，必填）、`engine`、`version`、`name`、`listen_host`（数据库监听/连接地址，默认 `127.0.0.1`）、`port`、`service_name`、`managed`（`panel`/`existing`）、`status`、`admin_user`、`admin_secret_id`、`config_json`、`observed_json`（Agent 回传的数据目录/版本/状态只读摘要）、`last_checked_at`、`last_error`、`created_at`、`updated_at`、`version`。唯一 `(host_id, engine, port)`。
- `database_accounts`：`id`、`instance_id`、`username`、`kind`（`database`/`user`）、`database_name`、`privileges_json`、`secret_id`、`created_at`。
- 凭据：管理员密码/用户密码经 `secrets` 加密存储（`secret_id`）；接口默认只返回 `has_password`/掩码；揭示明文需要 `secrets:reveal` 且写审计。**不把密码放入 URL/日志/Job 参数 JSON 明文**；Job 参数只存引用。

### 3.2 生命周期操作

- **安装/纳管**：API 先校验 engine/端口/名称/管理员密码（未提供则生成 32 字符 URL-safe 密码），加密写入 `secrets` 并插入 `database_instances(status=installing)`，入队 `databases.install` Job（参数仅含 `instance_id`）→ Agent 按 apt/dnf/pacman 包映射安装 MariaDB/PostgreSQL/Redis → systemd 启动并等待端口就绪 → 初始化管理员（MariaDB 用本地 socket 创建/更新 TCP 管理员账号；PostgreSQL 用 `runuser -u postgres psql` 创建/更新 superuser 密码，dnf 自动 `postgresql-setup --initdb`、Arch 自动 `initdb`；Redis 通过内置 RESP 客户端设置 `requirepass` 并 `CONFIG REWRITE`）→ 以新凭据验证连通性 → 更新实例版本/服务名/状态/observed；失败标记 `error` 并保留错误摘要（不删除数据）。安装只允许回环 `listen_host`，端口已被监听时提示改用纳管。
- **纳管已有实例**（`managed=existing`）：API 携带引擎/地址/端口/管理员凭据调用 Agent `databases.test_auth` 验证连接与读取版本（失败返回 422 `connection_failed` 且不登记）；成功后加密保存凭据并写入实例记录，不修改系统配置。
- **启停/重启**：`POST /database-instances/{id}/actions` 同步调用 Agent `databases.instance_action`（`start/stop/restart`，systemd 操作并读回 `is-active`），更新状态/`observed.service_state`/`last_checked_at`，失败保留错误。
- **删除/卸载**：`DELETE /database-instances/{id}?forget=true` 仅移除面板登记并清理管理员/账号密文，不删除宿主数据/包；缺少 `forget=true` 返回 400（卸载包/删除数据留给显式运维/后续版本）。
- **状态查询**：`GET /database-instances` 合并 Agent 能力与数据库登记；`POST /{id}/test-connection` 使用已存管理员凭据调用 `databases.test_auth` 验证认证与版本并更新 `last_checked_at`；全局 `POST /database-instances/test-connection` 保留 TCP 端口测试。

### 3.3 数据库与账号管理

- **MySQL/MariaDB**：客户端命令优先 `mariadb`，回退 `mysql`；所有 SQL 通过 stdin 传入，凭据写入临时 0600 `--defaults-extra-file`（连接后立即删除，文件含转义后的 user/password，拒绝换行注入）：
  - 创建数据库：`CREATE DATABASE \`name\` [CHARACTER SET ...] [COLLATE ...]`（标识符严格 `[A-Za-z0-9_]{1,64}`，字符集/排序白名单，拒绝系统库名）；
  - 创建用户：`CREATE USER 'name'@'host' IDENTIFIED BY ...`（用户名/主机白名单校验，密码 8-256 字符单行并转义；主机默认 `localhost`）；
  - 授权/回收：`GRANT|REVOKE <白名单权限> ON \`db\`.* TO|FROM 'user'@'host'`（支持 ALL/SELECT/INSERT/UPDATE/DELETE/CREATE/DROP/ALTER/INDEX/REFERENCES/CREATE TEMPORARY TABLES/LOCK TABLES/EXECUTE/EVENT/TRIGGER/SHOW VIEW/CREATE VIEW）；
  - 变更密码 `ALTER USER ... IDENTIFIED BY ...`；删除用户/数据库需 API 确认字段（`confirm=true` / `confirm_name`）。
- **PostgreSQL**：本地管理员初始化使用 `runuser -u postgres -- psql`（无 `runuser` 时回退 `su -s /bin/sh postgres -c psql`）；业务操作使用 `psql` + 子进程 `PGPASSWORD` 环境变量 + stdin SQL（无明文命令行参数）；标识符白名单 + 双引号；数据库创建支持 `OWNER`；角色创建/改密/删除；授权将 CONNECT/CREATE/TEMPORARY/ALL 应用于 DATABASE，SELECT/INSERT/UPDATE/DELETE/TRUNCATE/REFERENCES/TRIGGER 应用于 `ALL TABLES IN SCHEMA public` 并设置 `ALTER DEFAULT PRIVILEGES`；回收走 REVOKE。
- **Redis**：内置最小 RESP 客户端（TcpStream + AUTH/PING/INFO/DBSIZE/CONFIG SET requirepass/CONFIG REWRITE），不依赖 `redis-cli`，密码不进入命令行；提供连通性/版本/OS/mode 信息、`DBSIZE`（`list_databases` 返回 `db0` key 数）与管理员密码修改；数据库/用户/授权操作返回 `not_supported`（Redis ACL 用户列 v0.2），不开放 FLUSHDB/FLUSHALL。
- **密码重置**：用户重置密码先调用 Agent 改密，成功后生成新密文并删除旧 secret；新建用户密码同样加密存储于 `database_accounts.secret_id`；失败不更新密文。
- **标识符/输入安全**：数据库名/用户名/主机/权限集合严格白名单与 SQL 字面量转义；DDL/DCL 只由固定模板与白名单权限生成，不接受任意 SQL；密码只经 stdin/temp defaults 文件/PGPASSWORD/RESP 传输。

## 4. Agent RPC 方法

| 方法 | 参数要点 | 返回/说明 |
|------|----------|-----------|
| `databases.capabilities` | `{}` | 已安装引擎/版本/客户端/默认服务名 |
| `databases.test_connection` | `{ host, port }` | TCP 连通性测试 |
| `databases.test_auth` | `{ engine, host, port, username, password }` | 真实认证/版本探测（MySQL/PG/Redis；失败脱敏） |
| `databases.install` | `{ engine, port, admin_user, admin_password }` | 安装引擎、初始化管理员、启动并验证；返回 `{engine, version, service_name, port, listen_host, status, observed}`，不回显密码 |
| `databases.instance_action` | `{ service_name, action }` | systemd `start/stop/restart` 并读回 `state/active` |
| `databases.list_databases` | `{ engine, host, port, admin_user, admin_password }` | 数据库列表（Redis 返回 `db0` DBSIZE，`supported=false`） |
| `databases.create_database` / `databases.drop_database` | `{ engine, host, port, admin_user, admin_password, name, charset?, collation?, owner? }` | 创建/删除数据库（Redis 返回 `not_supported`） |
| `databases.list_users` | `{ engine, host, port, admin_user, admin_password }` | 用户/主机列表（不含密码） |
| `databases.create_user` | `{ engine, host, port, admin_user, admin_password, username, password, user_host, grants?: GrantSpec[] }` | 创建用户并按授权列表 GRANT（不回显密码） |
| `databases.grant` | `{ engine, host, port, admin_user, admin_password, username, user_host, database, privileges, revoke? }` | 授权/回收（权限白名单映射） |
| `databases.drop_user` | `{ engine, host, port, admin_user, admin_password, username, user_host }` | 删除用户（server 侧确认字段 + 审计） |
| `databases.change_password` | `{ engine, host, port, admin_user, admin_password, username, user_host, new_password }` | 修改用户/管理员密码并验证（Redis 管理员 CONFIG SET + REWRITE） |

> 凭据只在本地 UDS RPC 内存中传递；Agent 不记录参数字段（操作日志仅记录 method/状态/结果摘要），子进程通过 stdin/temp 文件/环境变量/RESP 接收，不进入命令行。

> 密码字段经 Agent 调用传输时在 TLS-less UDS 本地传输；日志与错误中必须脱敏（`SecretString` + 自定义 Debug）。server 侧通过 `secrets` 解密后仅在请求内存中使用。

## 5. 浏览器 API 与事件

| 方法与路径 | 权限 | 说明 |
|------------|------|------|
| `GET /api/v1/database-instances` / `{id}` | `databases:read` | 实例列表/详情（`?host_id=`；含 `engines`、`items`、脱敏 `accounts`、状态/版本/端口、`has_password`） |
| `POST /api/v1/database-instances/install` | `databases:manage` | 安装引擎（`host_id`、`engine`、可选 `name/port/listen_host/admin_user/admin_password`；密码回环校验，空则生成；202 Job `databases.install`） |
| `POST /api/v1/database-instances/adopt` | `databases:manage` | 纳管已有实例（`engine/listen_host/port/admin_user/admin_password`；`test_auth` 失败 422 `connection_failed`；成功 201） |
| `POST /api/v1/database-instances/{id}/actions` | `databases:manage` | `start/stop/restart`（同步 systemd 操作并读回状态） |
| `DELETE /api/v1/database-instances/{id}?forget=true` | `databases:manage` | 从面板移除登记并清理密文（不删数据/包；缺 `forget=true` 400） |
| `GET /api/v1/database-instances/{id}/databases` | `databases:read` | 实际数据库列表（Redis 返回 `db0` DBSIZE，`supported=false`） |
| `POST /api/v1/database-instances/{id}/databases` | `databases:manage` | 创建数据库（`name, charset?, collation?, owner?`；登记 `database_accounts`） |
| `DELETE /api/v1/database-instances/{id}/databases/{name}` | `databases:manage` | 删除数据库（`confirm_name`；201/204） |
| `GET /api/v1/database-instances/{id}/users` | `databases:read` | 账号列表（Agent 实际列表 + 托管账号 `managed_id/has_password/grants`，不含密码） |
| `POST /api/v1/database-instances/{id}/users` | `databases:manage` | 创建用户（`username,password,user_host?,grants?`；密码加密登记；不回显密码） |
| `PATCH /api/v1/database-instances/{id}/users/{user}` | `databases:manage` | 修改密码（`password`）/授权（`grants`）/回收（`revoke`），可选 `user_host` |
| `DELETE /api/v1/database-instances/{id}/users/{user}` | `databases:manage` | 删除用户（`confirm=true`、`host=`；清理密文） |
| `POST /api/v1/database-instances/{id}/reveal-credential` | `secrets:reveal` + `databases:read` | 揭示管理员（默认）或 `kind=user` 托管的明文凭据；`Cache-Control: no-store`、写审计 |
| `POST /api/v1/database-instances/{id}/test-connection` | `databases:read` | 使用已存管理员凭据调用 `databases.test_auth` 验证认证/版本 |

- 事件：`resources` topic 的 `database.status`（启停/安装状态变化）；Job 日志走 `job`。
- 审计：`databases.install/adopt/action/create_database/delete_database/create_user/grant/delete_user/change_password/reveal_credential/forget`。

## 6. 安全约束

- 密码/密钥仅在请求内存与临时 0600 配置/子进程环境中短暂存在，Drop 清理临时文件；不写日志/审计/Job 参数；`Debug`/序列化响应脱敏。
- 子进程命令行不得出现明文密码：MySQL 使用 `--defaults-extra-file`（文件 0600 临时创建、Drop 清理，密码单行校验并转义）+ stdin SQL；PostgreSQL 使用 `PGPASSWORD` 子进程环境变量 + stdin SQL；Redis 直接使用 TcpStream RESP 协议，不调用外部客户端。
- 标识符严格白名单校验；DDL 语句由固定模板构造，不接受任意 SQL。
- 端口/路径校验：避免与面板 7080、Agent 等冲突提示；安装不覆盖已有数据目录，不删除用户数据。
- 纳管已有实例/管理员密码验证失败限制尝试频率（避免成为爆破工具）。
- v0.1 仅管理目标主机上的本机数据库实例（`listen_host` 默认 `127.0.0.1`）；远程数据库纳管与 TLS 选项属 v0.2+ 范围。多机时按 `host_id` 路由到目标主机 Agent，所有 API/审计/事件携带 `host_id`，单主机离线返回 `503 host_offline` 且不影响其他主机（见 [multi-host.md](../multi-host.md)）。

## 7. 异常与边界

- 包安装失败/无网络/仓库缺失：Job 失败带包管理器错误摘要；不留下半初始化服务（如已安装则提示重试/清理）。
- 服务启动失败（配置/目录权限/端口冲突）：返回错误与 journal 摘要；状态标记 `error`；不误删数据目录。
- 密码包含特殊字符：通过配置文件/stdin/环境变量安全传递；验证连接成功后才保存（安装时生成随机强密码）。
- 实例被外部停止/修改：状态查询显示实际状态；登记与探测不一致时提示 `drifted`/`error`。
- Redis 未设密码/受保护模式：纳管需管理员提供匹配配置；接口不尝试绕过保护模式。

## 8. v0.1 验收要点

- [x] `rspanel-database` 单测：标识符/主机/密码校验、MySQL/PostgreSQL 权限白名单与注入拒绝、字面量/临时配置转义、服务名校验；`databases_it` 集成测试（假 Agent）：安装 Job/生成密码不泄漏、失败状态、揭示权限与 no-store、纳管坏/好凭据、启停重启、验证连接、数据库/用户/识别/授权回收/重置密码、forget 清理、viewer 403、审计动作与无明文断言。
- [ ] 在 Debian/Ubuntu、Fedora/RHEL 系、Arch 至少各一种环境验证真实引擎安装/初始化/启停；未测环境记录在验收报告（ISSUE-024）。
- [x] API/Job/审计/数据库列表/页面响应无明文密码；reveal 需要 `secrets:reveal`、写审计且 `Cache-Control: no-store`。
- [x] 重复端口/名称冲突、缺少确认字段、只读角色拒绝、失败状态记录测试通过（真实引擎错误码与跨发行版包名差异待 ISSUE-024 实测）。

## 9. 后续规划

- 备份与恢复（v0.2，依赖 [scheduler-backup.md](scheduler-backup.md)）：`mysqldump`/`pg_dump`/Redis RDB、定时策略、S3/WebDAV。
- 参数/配置管理与性能面板、慢查询/连接列表、主从/集群、远程数据库主机纳管与 TLS、Redis ACL 账号管理。
