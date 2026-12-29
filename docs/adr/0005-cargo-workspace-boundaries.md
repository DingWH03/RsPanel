# ADR-0005: Cargo workspace crate 边界与依赖方向

- 状态：Accepted
- 日期：2026-12-29
- 相关文档/代码：[architecture.md](../architecture.md) §3、[modules/README.md](../modules/README.md)

## 背景

rspanel 覆盖多个宿主系统领域（主机、文件、终端、包管理、站点、数据库、容器、安全）与两端进程（非特权 server、root agent），还包含存储、协议、告警、插件与 CLI。若把所有逻辑放进两个大 crate，容易产生循环依赖、权限边界模糊（server 误用特权代码）与测试困难。需要明确的 workspace 划分与依赖方向，并作为编译期安全边界。

## 决策

采用 Cargo workspace 多 crate 结构：

- `rspanel-core`：纯领域类型、错误分类、配置结构、权限常量、ID/时间工具；无 I/O 与运行时依赖。
- `rspanel-proto`：浏览器 DTO、Agent RPC/事件、插件 manifest/host ABI 请求响应、utoipa schema；依赖 core。
- `rspanel-storage`：仓储 trait + SQLite/PostgreSQL/MySQL 实现 + 迁移 + 密钥信封存储；依赖 core（可选 DTO 映射）。
- `rspanel-agent-client`：server 侧 Agent 传输客户端（UDS HTTP/SSE/WS/文件流、超时/重试/能力缓存）；依赖 proto。
- 领域执行 crate：`rspanel-host`、`rspanel-fs`、`rspanel-terminal`、`rspanel-pkg`、`rspanel-sites`、`rspanel-database`、`rspanel-container`、`rspanel-security`；依赖 core/proto，由 `rspanel-agent` 组合。
- 服务端相关 crate：`rspanel-server`（依赖 core/proto/storage/agent-client/alerts/plugin/scheduler）、`rspanel-alerts`、`rspanel-plugin`、`rspanel-scheduler`（v0.2）、`rspanel-ctl`。
- 前端 `web/` 独立包，不直接依赖 Rust 源码，仅消费 OpenAPI 生成物。

**依赖规则**：

1. `rspanel-server` **禁止**依赖任何领域执行 crate（host/fs/terminal/pkg/sites/database/container/security）；只能通过 `rspanel-agent-client` 与 `rspanel-proto` 交互。这使“server 不直接做特权操作”成为编译期保障。
2. `rspanel-agent` 可组合领域 crate，但领域 crate 之间避免循环依赖；公共工具（如 CommandRunner/路径安全）放在被依赖的底层 crate 或通过 trait 注入。
3. 跨模块共享的线协议类型必须位于 `rspanel-proto`，禁止在 handler/module 私自定义同名结构。
4. 依赖新增需评审并保持版本集中管理；`cargo deny`/`cargo tree` 检查边界。

## 后果

### 正面

- 权限边界可被编译依赖图验证；领域模块可独立测试/复用（fake 适配器）。
- 编译并行度与增量编译更好；职责清晰，便于多人/多任务协作。
- 未来多节点 Agent 可复用 `rspanel-proto` 与 `agent-client`。

### 代价/风险

- crate 数量较多，样板/跨 crate 类型转换增加；需要避免“过度拆分”与循环依赖。
- 共享类型变动引起多 crate 重编译；需要合理拆分公共依赖。
- 依赖边界需 CI 持续检查，否则易被无意打破。

### 缓解

- 合并过细的辅助模块；公共小工具放 core/已存在底层 crate；定期用 `cargo tree`/依赖检查脚本验证方向。
- 契约类型集中在 proto，减少跨 crate 直接依赖实现。

## 备选方案

| 方案 | 放弃原因 |
|------|----------|
| 单一 crate 多个 bin（server/agent/ctl） | 权限边界无法编译期保证；模块耦合高，难以独立测试 |
| 按 `server`/`agent`/`common` 三个大 crate | 领域逻辑仍混在一起，Agent 难以按模块测试演进，后续拆分成倍 |
| 多仓库 | 版本同步/契约发布/CI 成本高；文档与代码同仓更利于文档驱动 |

## 验证

- 自动测试/检查：CI `cargo tree -p rspanel-server` 断言不含特权领域 crate；workspace check/test/clippy；依赖方向评审清单。
- 手工/跨平台待验证项：M1 建立骨架后核对实际依赖图与文档一致。
