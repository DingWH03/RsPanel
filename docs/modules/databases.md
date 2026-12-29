# 数据库管理模块（databases）

> 实现状态（v0.1.0 未发布）：已实现 MySQL/PostgreSQL/Redis 能力探测与 TCP 连通性测试接口/页面；实例纳管、启停、库/用户/授权管理待完成。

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

- `databases.capabilities`：探测已安装引擎/版本/服务单元/数据目录/客户端工具（`mysql`/`mariadb`、`psql`、`redis-cli`）与初始化状态（如 PostgreSQL 集群是否已 initdb、Debian 的 `pg_lsclusters`、MariaDB 数据目录是否初始化）。
- 发行版差异封装在 `rspanel-pkg` 与引擎适配器：不假设服务名/配置路径完全一致，优先调用发行版提供的管理工具（如 `mariadb-install-db`、`postgresql-setup --initdb`、`pg_createcluster` 可用时），否则回退到标准初始化命令。
- **安装**：通过 Job（`databases.install`）调用 `rspanel-pkg` 安装对应包并初始化/启动服务；失败输出日志并保持系统可清理；不覆盖已有数据目录；若检测到已有实例，提示纳管而非重复安装。

## 3. 实例模型与生命周期

### 3.1 数据模型

- `database_instances`：`id`、`host_id`（执行/托管节点，必填）、`engine`、`version`、`name`、`listen_host`（数据库监听/连接地址，默认 `127.0.0.1`）、`port`、`service_name`、`managed`（`panel`/`existing`）、`status`、`admin_user`、`admin_secret_id`、`config_json`、`observed_json`（Agent 回传的数据目录/版本/状态只读摘要）、`last_checked_at`、`last_error`、`created_at`、`updated_at`、`version`。唯一 `(host_id, engine, port)`。
- `database_accounts`：`id`、`instance_id`、`username`、`kind`（`database`/`user`）、`database_name`、`privileges_json`、`secret_id`、`created_at`。
- 凭据：管理员密码/用户密码经 `secrets` 加密存储（`secret_id`）；接口默认只返回 `has_password`/掩码；揭示明文需要 `secrets:reveal` 且写审计。**不把密码放入 URL/日志/Job 参数 JSON 明文**；Job 参数只存引用。

### 3.2 生命周期操作

- **安装/纳管**：`databases.install` Job（`host_id`、engine、version?、port、listen_host?、admin 凭据自动生成；数据目录由 Agent 按引擎/发行版解析，可选低风险覆盖参数）→ 安装包 → 初始化（若需要设置 root/`postgres` 密码或本地 socket 认证策略）→ 启动并等待就绪（端口/健康探测，超时）→ 生成管理员凭据并加密存储 → 写入 `database_instances`（含 `host_id`，成功终态后）→ 返回连接信息。
- **纳管已有实例**（`managed=existing`）：探测已运行实例/服务，验证管理员连接（用户提供凭据），登记并加密保存，不修改系统配置（除可选改密码等显式操作）。
- **启停/重启**：`databases.instance_action` Job/同步：`start/stop/restart`；通过 systemd 操作；成功后刷新状态；失败返回 journal 摘要（截断脱敏）。
- **删除/卸载**：默认只移除面板登记（`forget`，不删数据/包）；删除实例数据/卸载包需显式高级操作并二次确认（v0.1 可仅在纳管登记移除提供，卸载包留给包管理/后续）。
- **状态查询**：`databases.instances`/`databases.test_connection` 返回运行状态、版本、端口监听、连通性、最近错误。

### 3.3 数据库与账号管理

- **MySQL/MariaDB**：通过本地 socket/管理员凭据执行 SQL（用受保护临时配置文件 `--defaults-extra-file`（0600）或 stdin 避免命令行传密码）：
  - 创建数据库：`CREATE DATABASE ... CHARACTER SET ... COLLATE ...`（库名标识符严格校验 `^[A-Za-z0-9_]{1,64}$`，字符集/排序白名单）；
  - 创建用户：`CREATE USER 'name'@'host' IDENTIFIED BY ...`（用户名/主机白名单校验，密码随机生成或用户提供并检查强度；主机默认 `localhost`/`127.0.0.1`，可配置 `%` 时提示风险）；
  - 授权/回收：`GRANT ... ON db.* TO ...`，权限集合白名单（ALL PRIVILEGES/SELECT/INSERT/UPDATE/DELETE/CREATE/DROP/ALTER/INDEX/REFERENCES 等）；
  - 删除用户/数据库需二次确认（删除数据库要求 `confirm_name`），写审计。
- **PostgreSQL**：以 `postgres` 系统用户/管理员角色执行（本地 `sudo -u postgres psql` 或 TCP 管理员连接，按探测结果）：
  - 创建数据库（owner）、创建角色/用户（LOGIN PASSWORD）、授权（CONNECT/ALL/读写等白名单）、修改密码、删除（需确认）；
  - 标识符严格校验/引号转义（使用驱动/参数化无法用于 DDL 标识符，因此使用白名单正则 + 正确双引号转义）。
- **Redis**：管理员密码（`requirepass` 配置或纳管时提供）通过 `redis-cli`（`--no-auth-warning` + 环境/受保护配置传密，避免 `-a` 暴露进程列表）或 RESP 协议客户端执行：实例信息、`DBSIZE` 与连通性；**不开放 FLUSHDB/FLUSHALL 等危险清空**；Redis 账号管理 v0.1 简化（仅密码/连通性/信息，ACL 用户 v0.2）。
- **密码重置**：修改管理员/账号密码后使用新凭据验证连通性，再更新密文；失败保留旧值/告警。
- **标识符/输入安全**：数据库名、用户名、主机、权限集合均严格白名单校验；禁止分号/引号/通配注入；权限列表映射为显式 SQL 片段（不接受任意 SQL 字符串）。

## 4. Agent RPC 方法

| 方法 | 参数要点 | 返回/说明 |
|------|----------|-----------|
| `databases.capabilities` | `{}` | 各引擎可用状态、已安装版本、服务/工具/数据目录、已纳管候选 |
| `databases.install` | `{ host_id, engine, port?, listen_host?, admin: { username, password } }` | Job 流式日志；成功返回实例信息（不返回密码） |
| `databases.instances` | `{}` | 已安装/运行实例探测结果（服务状态、端口、版本、数据目录） |
| `databases.apply` | `{ instance: InstanceSpec, admin_password?: SecretRef }` | 更新配置（v0.1 主要登记/密码验证/端口探测；有限配置项） |
| `databases.instance_action` | `{ instance_id, action: "start"|"stop"|"restart" }` | 状态结果/错误 |
| `databases.create_database` | `{ instance_id, name, charset?, collation?, owner? }` | 结果与数据库信息 |
| `databases.create_user` | `{ instance_id, username, password, host?, privileges?: GrantSpec[] }` | 创建结果（不回显密码） |
| `databases.grant` | `{ instance_id, username, host?, database, privileges, revoke?: bool }` | 授权/回收结果 |
| `databases.delete_database` / `databases.delete_user` | `{ instance_id, name / username, host? }` | 删除结果（server 侧确认字段 + 审计） |
| `databases.test_connection` | `{ instance_id, username?, password? }` | 连通性/认证结果（错误脱敏，不返回密码/完整连接串） |
| `databases.change_password` | `{ instance_id, username, new_password, admin_context? }` | 重置密码并验证 |

> 密码字段经 Agent 调用传输时在 TLS-less UDS 本地传输；日志与错误中必须脱敏（`SecretString` + 自定义 Debug）。server 侧通过 `secrets` 解密后仅在请求内存中使用。

## 5. 浏览器 API 与事件

| 方法与路径 | 权限 | 说明 |
|------------|------|------|
| `GET /api/v1/database-instances` / `{id}` | `databases:read` | 实例列表/详情（支持 `?host_id=` 过滤；含 `host_id`、状态、版本、端口；管理员凭据仅 `has_password`/掩码） |
| `POST /api/v1/database-instances/install` | `databases:manage` | 安装引擎（必填 `host_id`；202 Job；`engine, port?, listen_host?, admin_username?, admin_password?` 密码可由服务生成） |
| `POST /api/v1/database-instances/adopt` | `databases:manage` | 纳管已有实例（验证连通性并登记） |
| `POST /api/v1/database-instances/{id}/actions` | `databases:manage` | `start/stop/restart`（202/同步按操作） |
| `DELETE /api/v1/database-instances/{id}` | `databases:manage` | 从面板移除登记（`forget=true`；默认不删数据/包；审计） |
| `GET /api/v1/database-instances/{id}/databases` | `databases:read` | 数据库列表（经 Agent 查询实际实例） |
| `POST /api/v1/database-instances/{id}/databases` | `databases:manage` | 创建数据库 |
| `DELETE /api/v1/database-instances/{id}/databases/{name}` | `databases:manage` | 删除数据库（`confirm_name`） |
| `GET /api/v1/database-instances/{id}/users` | `databases:read` | 账号列表（密码脱敏） |
| `POST /api/v1/database-instances/{id}/users` | `databases:manage` | 创建用户/授权 |
| `PATCH /api/v1/database-instances/{id}/users/{user}` | `databases:manage` | 授权/回收/重置密码 |
| `DELETE /api/v1/database-instances/{id}/users/{user}` | `databases:manage` | 删除用户（确认） |
| `POST /api/v1/database-instances/{id}/reveal-credential` | `secrets:reveal` + `databases:read` | 短时返回明文凭据（写审计，不缓存） |
| `POST /api/v1/database-instances/{id}/test-connection` | `databases:read` | 连通性测试 |

- 事件：`resources` topic 的 `database.status`（启停/安装状态变化）；Job 日志走 `job`。
- 审计：`databases.install/adopt/action/create_database/delete_database/create_user/grant/delete_user/change_password/reveal_credential/forget`。

## 6. 安全约束

- 密码/密钥只在内存短暂存在并 `zeroize`；不写日志/审计/Job 参数；`Debug` 脱敏。
- 子进程命令行不得出现明文密码：使用 `--defaults-extra-file`（MariaDB/MySQL，文件 0600 临时创建后清理）、`PGPASSWORD` 环境变量（仅子进程环境，`env_clear` 后设置）或从 stdin 输入；`redis-cli` 用 `REDISCLI_AUTH` 环境变量传入。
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

- 在 Debian/Ubuntu、Fedora/RHEL 系、Arch 至少各一种环境验证引擎安装/初始化/启停；不支持或未测环境记录在验收报告。
- MySQL/MariaDB、PostgreSQL 的数据库/用户/授权/删除（含确认）与连接测试端到端通过；Redis 连通性/信息/密码管理通过。
- 明文密码不出现在进程命令行、日志、审计、Job 参数、API 列表响应；reveal 接口审计且需权限。
- 标识符/权限输入注入测试、重复端口/已存在实例处理、服务失败恢复行为测试通过。

## 9. 后续规划

- 备份与恢复（v0.2，依赖 [scheduler-backup.md](scheduler-backup.md)）：`mysqldump`/`pg_dump`/Redis RDB、定时策略、S3/WebDAV。
- 参数/配置管理与性能面板、慢查询/连接列表、主从/集群、远程数据库主机纳管与 TLS、Redis ACL 账号管理。
