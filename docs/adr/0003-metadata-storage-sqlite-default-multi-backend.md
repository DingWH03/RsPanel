# ADR-0003: 元数据默认 SQLite，可切换 PostgreSQL / MySQL

- 状态：Accepted
- 日期：2026-12-29
- 相关文档/代码：[data-model.md](../data-model.md)、[architecture.md](../architecture.md)、[modules/server-api.md](../modules/server-api.md)

## 背景

面板自身的元数据（用户、角色、会话、设置、审计、任务、告警、站点/数据库/应用登记、插件授权等）需要一个轻量、零外部依赖的默认存储以适配 1C1G 小主机与单机安装体验；同时部分用户希望使用已有的 PostgreSQL 或 MySQL 实例。用户明确选择 **SQLite 默认，可切换 PG/MySQL**。

## 决策

- **默认 SQLite**：文件 `/var/lib/rspanel/server/rspanel.db`；WAL 模式、`foreign_keys=ON`、`busy_timeout`；单写连接 + 读连接池；启动自动执行迁移（可关闭为仅检查）。
- **可切换**：`rspanel-storage` 定义仓储 trait 与三套实现（SQLite / PostgreSQL / MySQL），各自维护 `migrations/{sqlite,postgres,mysql}/`；配置 `[database].url` 选择后端。官方发布包启用三种驱动（feature 开关支持精简构建仅 SQLite）。
- **统一逻辑模型**：ID 为 UUID v7 字符串（TEXT/CHAR(36)）、时间为 UTC epoch 毫秒 INTEGER/BIGINT、JSON 存 TEXT、布尔按方言映射；避免依赖方言专有语法/函数，必要时由仓储实现分方言 SQL。
- **单实例约束**：v0.1 只支持单个 server 实例访问元数据库（SQLite 文件锁/数据库锁检查）；不承诺多写并发与高可用。
- **迁移策略**：只增不破坏（扩展-回填-收缩）；大表回填分批；三后端迁移在同一 PR 完成并通过从空库/上一版本升级测试；旧版本可向后兼容运行一个版本周期。
- **凭据保护**：敏感数据不直接存明文，使用 `secrets` 表信封加密（见 ADR-0011）；不因后端切换改变加密语义。
- **主机维度扩展（ADR-0013）**：所有宿主作用域表含 `host_id` 并按主机复合唯一（如 `sites(host_id,name)`、`database_instances(host_id,engine,port)`）；v0.1 仅 `local`；控制面不保存受管宿主绝对路径。三后端迁移分别使用各自合法 DDL（例如 MySQL 8 不支持 `CREATE INDEX IF NOT EXISTS`，直接使用普通 `CREATE INDEX`，由迁移版本表保证只执行一次）。

## 后果

### 正面

- 默认安装零外部依赖，适合小内存 ARM 设备与单机体验；运维备份简单（单文件 + WAL）。
- 有外部数据库需求的用户可切换 PG/MySQL，不必更换面板；仓储抽象便于测试与隔离 SQL。
- 统一逻辑约定降低方言差异与迁移复杂度。

### 代价/风险

- 三后端实现与测试成本（迁移、SQL 差异、并发/锁语义不同）；SQLite 并发写能力有限。
- 部分高级 SQL 特性（JSON 查询、全文检索）不可用或需应用层处理。
- 从 SQLite 切换 PG/MySQL 无自动数据迁移工具（v0.1），需导出/导入或重新初始化。

### 缓解

- 统一逻辑模型 + 仓储 trait；CI 使用 PG/MySQL 容器跑迁移与集成矩阵；避免方言特有语法。
- 查询必须命中索引/分页/时间范围，大批量写批处理；保留策略清理分批避免长写锁。
- 文档明确单实例限制与切换说明；后续评估迁移工具。

## 备选方案

| 方案 | 放弃原因 |
|------|----------|
| 仅 SQLite | 无法满足希望使用已有 PG/MySQL 的用户；并发扩展受限 |
| 仅 PostgreSQL | 默认安装增加外部依赖与运维门槛 |
| 必须内嵌/弱依赖的 sled/RocksDB 等 KV | 关系查询/事务/审计/报表需求强；生态与工具不如 SQL |
| 首期即支持多实例高可用 | 超出单机定位，显著增加复杂度 |

## 验证

- 自动测试/检查：三后端从空库迁移 + 升级迁移测试；仓储单测/集成测试（事务、唯一约束、分页、并发条件更新）；SQLite WAL/锁测试。
- 手工/跨平台待验证项：真实 PostgreSQL 16+/MySQL 8+ 环境迁移与常见操作验证；大表（10 万级审计/指标）查询性能基准。
