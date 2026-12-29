# ADR-0009: 文档驱动开发与文档信息架构

- 状态：Accepted
- 日期：2026-12-29
- 相关文档/代码：[docs/README.md](../README.md)、[iteration-workflow.md](../iteration-workflow.md)

## 背景

RsPanel 的目标是长期演进的较大项目，涉及安全边界、宿主系统、多模块、多数据库后端与插件 ABI。参考维护者的 `uchat` 与 `rsTerminal` 项目，二者均使用 `docs/architecture.md`、`docs/adr/`、`features.md`/`roadmap.md` 分离与验收归档等做法；但 uchat 的 `iteration-plan.md` 式持续膨胀、文档与实现漂移也是已知风险。用户明确要求**文档驱动开发**、先完成各类文档与详细/模块设计。

## 决策

- **文档先行**：需求/模块/协议/数据模型/安全默认值/ADR 在实现前形成可评审文档；实现中如需偏离，先更新文档/ADR 并评审，不静默偏离。
- **信息架构**：
  - 产品/场景：`product-requirements.md`、`use-cases.md`、`glossary.md`。
  - 系统/契约：`architecture.md`、`detailed-design.md`、`protocols.md`、`data-model.md`、`security-model.md`、`api/README.md`、`modules/*.md`。
  - 计划/状态分离：`features.md` 只记已实现并通过验收的能力（标注版本）；`roadmap.md` 是唯一活跃计划入口（里程碑 + `ISSUE-NNN`）；`archive/` 只读保存验收摘要。
  - 治理/工程：`development.md`、`testing.md`、`release-process.md`、`deployment.md`、`ui-guidelines.md`、`performance.md`、`iteration-workflow.md`、`adr/`。
  - 用户文档：`user-guide/`（英文）与 `user-guide/zh-CN/`（中文镜像）；根 README 中英。
- **ADR**：跨模块边界、协议/数据/安全默认值/难以回退决策新增 `docs/adr/NNNN-*.md` 并更新索引。
- **语言分工**：工程文档中文为主（标识符/命令/文件名保持原文）；根 README 与用户手册中英双语且结构/默认值同步。
- **验证与同步**：PR/迭代检查文档链接、OpenAPI/生成物漂移、模块文档与代码一致；验收通过才更新 `features.md` 并清理 roadmap；`CHANGELOG.md` 面向用户简洁记录。
- **审阅规则**：用户要求先审阅时文档修改保持未提交；未经明确要求不推送/发布。

## 后果

### 正面

- 设计在编码前暴露冲突与边界问题（权限、协议、数据模型、回滚），减少返工。
- 新协作者/后续迭代可从文档快速理解“为什么这样设计”；关键决策可追溯。
- 计划与状态分离，避免文档无限膨胀或“已完成/未完成”混乱。

### 代价/风险

- 前期文档投入大；后续维护成本高，容易出现文档与实现漂移。
- 文档数量多可能造成入口分散/重复；过度设计风险（实现前细节不确定）。
- 用户手册在实现前只能写“规划稿”，后续需要同步更新。

### 缓解

- `docs/README.md` 统一索引与维护规则；模块文档/ADR 各司其职避免重复；`features/roadmap` 严格分流。
- 契约测试/CI 门禁与 PR 清单强制同步；实现阶段允许按评审结果调整文档，但必须显式同步。
- 在文档中标注状态/未验证项；用户手册在实现阶段逐模块更新并对照验收。

## 备选方案

| 方案 | 放弃原因 |
|------|----------|
| 代码优先、后补文档 | 安全边界与协议返工成本高；难以满足“文档驱动”要求 |
| 仅维护少量 README + 代码注释 | 复杂项目上下文丢失；模块/协议/安全/ADR 无法追溯 |
| 引入外部文档站/知识库 | 与仓库评审/版本同步割裂；当前阶段用仓库 Markdown + Mermaid 足够 |

## 验证

- 自动测试/检查：文档相对链接检查；OpenAPI/生成物漂移检查；PR 检查清单（文档/ADR/roadmap/CHANGELOG 同步）。
- 手工/跨平台待验证项：每轮验收核对功能清单与 roadmap 更新、用户手册中英一致性。
