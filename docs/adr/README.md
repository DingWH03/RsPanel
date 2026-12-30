# 架构决策记录（ADR）

本目录记录 RsPanel 中影响长期演进的关键架构决策。每条 ADR 说明背景、决策、后果、备选方案与验证方式，作为实现、评审与回滚的基线。

## 索引

| 编号 | 标题 | 状态 | 关键主题 |
|------|------|------|----------|
| [0001](0001-rust-backend-react-frontend.md) | 后端采用 Rust（axum）与前端采用 React + TypeScript | Accepted | 技术栈、SPA、契约生成 |
| [0002](0002-dual-process-privilege-model.md) | 非特权控制面 + root Agent 双进程权限模型 | Accepted | 最小权限、UDS、SO_PEERCRED、未来多节点 |
| [0003](0003-metadata-storage-sqlite-default-multi-backend.md) | 元数据默认 SQLite，可切换 PostgreSQL / MySQL | Accepted | 存储抽象、迁移、单实例 |
| [0004](0004-rest-openapi-ws-sse.md) | 对外 REST + OpenAPI，实时使用 WS/SSE | Accepted | API 契约、Problem Details、事件流 |
| [0005](0005-cargo-workspace-boundaries.md) | Cargo workspace crate 边界与依赖方向 | Accepted | 模块化、编译期权限边界 |
| [0006](0006-linux-distro-abstraction-systemd-packages.md) | Linux 发行版适配：systemd + apt/dnf/pacman | Accepted | deb/rpm/pacman、能力探测、适配层 |
| [0007](0007-app-store-declarative-templates.md) | 应用商店采用声明式模板与受管 Compose 栈 | Accepted | 模板、变量校验、安全挂载、数据保留 |
| [0008](0008-wasm-plugin-system.md) | 插件采用 WASM Component Model 沙箱 | Accepted | wasmtime、WIT host ABI、权限、UI iframe |
| [0009](0009-documentation-driven-development.md) | 文档驱动开发与文档信息架构 | Accepted | 文档先行、ADR、features/roadmap 分离、验收归档 |
| [0010](0010-authentication-session-rbac.md) | 认证、会话、API Token 与 RBAC 模型 | Accepted | setup token、Cookie+CSRF、TOTP、权限字符串 |
| [0011](0011-secrets-envelope-encryption.md) | 凭据信封加密与主密钥管理 | Accepted | XChaCha20-Poly1305、主密钥、脱敏、审计 |
| [0012](0012-job-model-and-realtime-events.md) | 异步 Job 模型与事件总线 | Accepted | 202 Job、状态机、并发/取消/恢复、SSE/WS |
| [0013](0013-multi-host-agent-gateway.md) | 多机扩展采用出站 mTLS Agent Gateway 与统一主机上下文 | Accepted | Agent Gateway、主机证书/注册、`host_id`、主机范围权限、围栏对账、滚动升级 |
| [0014](0014-app-store-repositories.md) | 应用商店采用独立 Git 仓库作为官方与用户自定义应用源 | Accepted | 官方商店独立仓库、多源、签名/TOFU、快照缓存、受限 Git 同步 |

## 状态约定

- `Proposed`：已提出，尚未确认或实现。
- `Accepted`：已作为当前设计/实现基线（基于已确认的架构选择）；后续变更需新增 ADR 或在原 ADR 标记被取代。
- `Superseded by NNNN`：被后续 ADR 取代，保留历史原因。
- `Deprecated`：不再采用，代码中可能仍有过渡实现。

## 新增 ADR 流程

1. 复制 [template.md](template.md) 为 `NNNN-<short-kebab-title>.md`，编号递增。
2. 填写背景、决策、后果、备选方案与验证方式；未拍板时状态写 `Proposed`。
3. 更新本索引；用户确认/实现落地后改为 `Accepted`。
4. 若新决策取代旧决策，更新旧 ADR 状态并在两者中交叉链接。
5. ADR 属于文档变更；用户要求先审阅时保持未提交。

## 相关文档

- 架构现状：[architecture.md](../architecture.md)
- 多机扩展：[multi-host.md](../multi-host.md)
- 详细设计：[detailed-design.md](../detailed-design.md)
- 安全模型：[security-model.md](../security-model.md)
- 模块地图：[modules/README.md](../modules/README.md)
- 文档驱动流程：[iteration-workflow.md](../iteration-workflow.md)
- 文档索引：[README.md](../README.md)
