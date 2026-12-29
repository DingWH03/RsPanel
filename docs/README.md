# rspanel 文档索引

本目录是 rspanel 的工程与用户文档入口。项目采用**文档驱动开发**：需求、架构、详细设计、模块契约与安全边界先形成可评审文档，再进入实现；实现验收完成后更新功能清单与变更记录。

> 当前状态：**文档基线（v0.1.0）**，业务实现尚未开始。所有“已实现”能力以 [features.md](features.md) 为准。

## 推荐阅读路径

| 目标 | 先读 |
|------|------|
| 了解产品定位、范围与非目标 | [product-requirements.md](product-requirements.md) |
| 了解参与者、业务场景与核心交互 | [use-cases.md](use-cases.md) |
| 理解系统分层、进程拓扑、模块边界与数据流 | [architecture.md](architecture.md) |
| 理解关键流程、状态机、并发与失败处理 | [detailed-design.md](detailed-design.md) |
| 按模块查阅职责、接口、数据与验收要点 | [modules/README.md](modules/README.md) |
| 查看浏览器 API 约定与错误模型 | [api/README.md](api/README.md) |
| 查看 Agent RPC、事件、终端协议与插件边界 | [protocols.md](protocols.md) |
| 查看逻辑数据模型、迁移与多后端策略 | [data-model.md](data-model.md) |
| 查看威胁模型、信任边界与安全约束 | [security-model.md](security-model.md) |
| 查看关键架构决策及取舍 | [adr/README.md](adr/README.md) |
| 查看当前已实现能力 | [features.md](features.md) |
| 查看计划功能、里程碑与工程任务 | [roadmap.md](roadmap.md) |
| 参与开发、测试、发布 | [development.md](development.md) / [testing.md](testing.md) / [release-process.md](release-process.md) |
| 部署与配置参考 | [deployment.md](deployment.md) |
| 前端设计规范与 UI 准则 | [ui-guidelines.md](ui-guidelines.md) |
| 性能目标与测量方法 | [performance.md](performance.md) |
| 文档驱动迭代流程 | [iteration-workflow.md](iteration-workflow.md) |
| 统一术语 | [glossary.md](glossary.md) |
| 最终用户文档 | [English](user-guide/README.md) / [简体中文](user-guide/zh-CN/README.md) |

## 文档清单

### 根目录公开与治理文档

- [../README.md](../README.md) / [../README.zh-CN.md](../README.zh-CN.md)：项目首页、设计要点、文档导航与规划中的快速开始。
- [../CONTRIBUTING.md](../CONTRIBUTING.md)：贡献流程入口、提交与文档要求。
- [../SECURITY.md](../SECURITY.md)：漏洞报告渠道与安全基线要求。
- [../CHANGELOG.md](../CHANGELOG.md)：面向用户的版本变更记录。
- [../VERSION](../VERSION)：当前版本号唯一来源（`0.1.0`）。
- [../LICENSE](../LICENSE)：MIT 许可证。

### 产品、架构与详细设计

- [product-requirements.md](product-requirements.md)：产品定位、角色、v0.1 功能范围、非功能需求、约束与成功标准。
- [use-cases.md](use-cases.md)：参与者、用例清单、核心业务场景与异常场景。
- [architecture.md](architecture.md)：总体分层、进程与权限拓扑、Cargo workspace 边界、前后端架构、数据流与演进约束。
- [detailed-design.md](detailed-design.md)：启动初始化、认证会话、请求链路、Agent RPC、Job、配置变更安全模式、终端/文件、监控、插件、告警等关键流程与状态机。
- [protocols.md](protocols.md)：Server↔Agent 协议、浏览器实时协议（WS/SSE）、错误与版本协商、插件 host ABI 边界。
- [data-model.md](data-model.md)：逻辑数据模型、实体关系、字段约定、索引、迁移与 SQLite/PostgreSQL/MySQL 映射。
- [security-model.md](security-model.md)：资产、信任边界、威胁分析、安全控制与已知边界。
- [performance.md](performance.md)：性能与容量目标、采样与限流策略、基准方法。

### 模块设计

- [modules/README.md](modules/README.md)：模块地图、所有权与依赖规则，以及各模块文档入口：

| 模块文档 | 范围 |
|----------|------|
| [modules/core-contracts.md](modules/core-contracts.md) | 领域模型、错误、配置、ID、时间、权限常量与共享契约 |
| [modules/server-api.md](modules/server-api.md) | 非特权 Web 服务：axum 路由、鉴权中间件、应用服务、静态 SPA、OpenAPI |
| [modules/privileged-agent.md](modules/privileged-agent.md) | root Agent：UDS 服务、能力注册、审计上下文、系统适配与生命周期 |
| [modules/host-monitoring.md](modules/host-monitoring.md) | 主机概览、指标采集、进程与服务管理、历史汇总 |
| [modules/terminal-files.md](modules/terminal-files.md) | Web 终端、PTY 会话、文件管理与受限编辑、上传下载、归档 |
| [modules/sites-proxy.md](modules/sites-proxy.md) | 网站、Nginx/OpenResty 配置渲染、TLS 证书与 ACME |
| [modules/databases.md](modules/databases.md) | MySQL/PostgreSQL/Redis 实例生命周期、账号与权限、连通性 |
| [modules/containers-apps.md](modules/containers-apps.md) | Docker 引擎、Compose 编排、应用商店模板与生命周期 |
| [modules/security-firewall.md](modules/security-firewall.md) | 防火墙后端、SSH 加固、fail2ban 与安全基线检查 |
| [modules/users-rbac.md](modules/users-rbac.md) | 用户、角色、权限、会话、API Token、TOTP |
| [modules/audit-alerts.md](modules/audit-alerts.md) | 审计日志、告警规则、通知通道与投递记录 |
| [modules/plugin-system.md](modules/plugin-system.md) | WASM 组件模型插件、manifest、权限、host ABI、UI 扩展与签名 |
| [modules/frontend.md](modules/frontend.md) | React 应用架构、设计系统、状态管理、API 客户端、实时与国际化 |
| [modules/scheduler-backup.md](modules/scheduler-backup.md) | 计划任务与备份恢复（v0.2 规划，预留接口与数据结构） |

### 开发、测试与治理

- [development.md](development.md)：工具链、仓库布局、分支模型、提交规范、质量门禁与本地开发流程。
- [testing.md](testing.md)：测试分层、契约测试、数据库/发行版矩阵、安全测试与测试夹具。
- [release-process.md](release-process.md)：版本策略、打包（deb/rpm/pacman）、签名现状与发布清单。
- [deployment.md](deployment.md)：部署拓扑、目录与配置、systemd 单元、反向代理、升级/回滚/卸载与排障。
- [ui-guidelines.md](ui-guidelines.md)：信息架构、布局、主题、组件、交互反馈、可访问性与 i18n。
- [iteration-workflow.md](iteration-workflow.md)：文档驱动迭代流程、评审点、范围控制与交付汇报规范。

### 状态与路线

- [features.md](features.md)：已实现能力清单（按版本归档；当前为空）。
- [roadmap.md](roadmap.md)：唯一活跃计划入口：里程碑、模块范围、未完成功能与工程任务（`ISSUE-NNN`）。
- `archive/`：验收完成后按版本/主题压缩保存的历史过程（首次归档时创建，只读）。

### 架构决策记录（ADR）

- [adr/README.md](adr/README.md)：ADR 索引、状态约定与新增流程。
- [adr/template.md](adr/template.md)：ADR 模板。
- `adr/0001-*.md` ~ `adr/0012-*.md`：当前基线的关键决策。

### API 与用户文档

- [api/README.md](api/README.md)：浏览器 API 约定、认证方式、分页/错误/异步任务模型、OpenAPI 生成物位置。
- [user-guide/README.md](user-guide/README.md)：用户手册索引（英文）。
- [user-guide/zh-CN/README.md](user-guide/zh-CN/README.md)：用户手册索引（简体中文镜像）。

## 文档维护规则

1. **文档先行、行为同步**：涉及新模块、协议、数据模型、权限或安全默认值的变更，先更新/新增对应文档或 ADR；实现落地后在同一轮更新文档，不事后补记。
2. **功能与计划分离**：已完成能力压缩写入 [features.md](features.md) 并标注引入版本；未完成功能、缺陷与工程任务只放在 [roadmap.md](roadmap.md)，使用 `ISSUE-NNN` 递增编号，不复用历史编号；验收通过后从 roadmap 移除。
3. **历史归档只读**：旧轮次过程与验收摘要压缩保存到 `archive/`（或 Git 历史），不作为当前事实源。
4. **架构决策进入 ADR**：跨模块边界、协议格式、存储结构、权限/安全默认值、并发与性能策略等难以回退的决策，新增 `docs/adr/NNNN-<kebab-title>.md` 并更新索引。
5. **分层清晰**：`use-cases.md` 写角色与业务场景；`architecture.md` 写结构、边界与数据流；`detailed-design.md` 写关键流程与状态机；模块文档写职责、接口、数据与验收；`protocols.md` 写线协议；`security-model.md` 写威胁与控制；不要把实现细节堆进用例文档。
6. **图表使用 Mermaid**：流程图、时序图、状态图优先使用 GitHub/GitLab 可直接渲染的 `mermaid` 代码块。
7. **不写死个人路径与凭据**：仓库内路径使用相对路径；示例配置只使用占位值；不出现真实密码、token、私钥或订阅地址。
8. **语言分工**：工程文档以中文为主；根 README 与用户手册维护中英文双语，且索引、结构、关键默认值保持同步；标识符、命令与文件名保持原文。
9. **验证证据优先**：未验证的平台、发行版、数据库或浏览器必须标注“未验证”，不得写成已通过。
10. **审阅期间保持未提交**：用户要求先审阅文档时，修改保持未提交状态，待确认后再提交。
