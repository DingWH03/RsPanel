# 文档驱动迭代流程

本文定义 RsPanel 的日常协作与交付流程：从问题/需求进入 `roadmap.md` 到文档评审、实现、验证、功能归档与交付汇报。目标是让文档成为可执行契约，避免“先写代码、文档漂移”。具体仓库操作 skill 见 [../.opencode/skills/rspanel-workflow/SKILL.md](../.opencode/skills/rspanel-workflow/SKILL.md)，CI/分支流水线见 [ci.md](ci.md)，文档校验脚本为 `scripts/check-docs-links.py` 与 `scripts/check-version.sh`。

## 1. 角色与输入

- **维护者（用户）**：确定范围与优先级，批准架构决策/ADR，决定是否提交/推送/发布。
- **实现者（协作者/AI）**：阅读现状文档与代码，提出方案与风险，按批准范围实现、验证、同步文档并如实汇报。
- **输入来源**：用户需求、Issue/PR、安全发现、性能/兼容性问题、模块验收缺口。

## 2. 标准流程

```mermaid
flowchart LR
    A["1. 需求/问题登记<br/>roadmap.md（ISSUE-NNN）"] --> B["2. 方案与文档<br/>更新模块/协议/数据模型/ADR"]
    B --> C{"3. 评审拍板<br/>（范围/风险/选项）"}
    C -->|需调整| B
    C -->|通过| D["4. 实现<br/>按最小边界与测试"]
    D --> E["5. 验证<br/>质量门禁 + 安全/兼容测试"]
    E --> F["6. 文档收口<br/>features/roadmap/CHANGELOG/用户文档"]
    F --> G["7. 交付汇报<br/>结论/证据/未验证项"]
```

### 步骤 1：确认现场与登记
- 先读相关文档与代码，运行 `git status --short`、查看近期提交，确认不覆盖用户已有改动。
- 新功能/缺陷/工程任务登记到 [roadmap.md](roadmap.md)（使用下一个 `ISSUE-NNN`，不复用；写明优先级/状态/目标/验收摘要）；不要在其他文档复制第二份活跃问题表。
- 纯咨询/检视请求：只读分析，不改业务代码；若用户要求写入文档，只改对应文档并保持待审阅状态。

### 步骤 2：方案与文档先行
- 涉及以下变化必须先更新文档/ADR 并获得确认（或按用户要求先呈现方案）：
  - 跨模块边界、进程/权限模型、Agent 协议、浏览器 API 契约、数据模型/迁移、权限字符串、安全默认值、插件 ABI、关键并发/性能策略；
  - 用户可见行为/默认值/安装部署方式变化（同步用户手册中英）。
- 方案比较：列出选项、取舍、风险与工作量（必要时拆分步骤/里程碑），倾向推荐选项并说明理由。
- 文档类型分工遵循 [README.md](README.md) 的维护规则：架构/详细设计/模块/协议/安全/ADR 各自归位，不把实现细节堆进用例文档。

### 步骤 3：评审拍板
- 范围、优先级、兼容性/发布策略、安全或治理规则等不确定点，先给选项让用户决定，不偷偷扩大 scope。
- 用户拍板后更新 roadmap 状态（如 `in-progress`）与 ADR 状态（`Proposed` → `Accepted`）。

### 步骤 4：实现
- 先建测试骨架/契约（可复现失败），再实现；遵守 [architecture.md](architecture.md) §3 依赖方向与模块文档的接口/错误码/权限约定。
- 最小改动、兼容旧数据/旧协议；不顺手做无关重构；生成物不手改。
- 实现中若发现文档设计不可行/需偏离：停止并更新文档/ADR 提案，评审后再继续，不静默偏离。

### 步骤 5：验证
- 运行完整门禁（见 [development.md](development.md) §4 与 [testing.md](testing.md)）：Rust fmt/clippy/test/doc/deny；前端 lint/typecheck/test/build；OpenAPI/生成物漂移；文档链接；涉及模块的系统/安全测试。
- 涉及共享 API/核心状态/数据库/安全边界必须跑全量测试与对应矩阵，不用部分测试替代；无法本地验证的平台/环境必须明确标注“未验证”。
- 性能敏感改动按 [performance.md](performance.md) 基准验证或说明。

### 步骤 6：文档收口
- 已完成能力压缩写入 [features.md](features.md)（大特性 → 子特性 + 引入版本，不含过程日志）；从 [roadmap.md](roadmap.md) 移除已完成项。
- 用户可见变化写入 [CHANGELOG.md](../CHANGELOG.md) 的当前版本/Unreleased 章节（简洁面向用户），同步中英用户手册。
- 若为验收/发布准备，可在 `docs/archive/` 保存压缩摘要（首次创建目录并更新索引引用）；更新模块文档/协议/数据模型/ADR 以匹配实现状态。
- 检查文档相对链接/锚点有效（`python3 scripts/check-docs-links.py`）、版本/CHANGELOG 一致（`./scripts/check-version.sh`）；中英用户手册同步 checklist：链接、结构、默认值、权限、命令、限制说明。

### 步骤 7：提交与汇报
- 提交粒度按主题拆分（Conventional Commits + DCO `-s`：`docs:`、`feat:`、`fix:`、`test:`、`chore:` 等）；文档与对应实现同 PR/同组提交；所有 PR 合并统一使用 merge commit（禁止 squash/rebase）。
- 仅当用户明确要求时执行 `git push`、创建/合并 PR、打 tag、创建 Release；默认本地提交或不提交，保持用户要求的状态。
- 汇报内容：结论/根因、关键改动与文件、验证命令与结果、未完成/待决策项、未验证平台、commit/分支状态；不夸大验证范围。

## 3. 版本号与变更记录习惯

- 版本号以 `VERSION` 为准；开发期改动进入 `CHANGELOG.md` 的 `[Unreleased]` 或当前未发布版本章节，发布时按 [release-process.md](release-process.md) 固化。
- 发布版本递增遵循 SemVer（见 [release-process.md](release-process.md)）；未经用户明确指令不改已发布 tag、不推送、不创建 Release。
- CHANGELOG 风格：按主题归纳用户可见变化，每条 1–2 句；不逐文件/逐测试罗列，不放内部路径/密钥；Release notes 复用精炼后的 CHANGELOG。

## 4. 审阅与范围控制

- 用户说“检视/评审/有没有问题”：只读分析（可运行只读命令/测试），不修改业务代码；如要求写入文档则只写入指定文档并保持未提交。
- 用户说“先看方案/先写文档”：文档写完保持未提交或明确告知待确认，不提前实现代码。
- 用户指定子范围时严格限定，不顺便做无关重构/升级；发现额外问题时记入 roadmap（NEW ISSUE-NNN）并汇报，由用户决定优先级。
- 不确定事实先查证（代码/文档/命令输出）；区分事实与推测；不编造已验证结果。

## 5. 文档维护细则

- 新增文档即使暂不能完整填写也先建页面与索引链接，避免断链；删除/重命名文档时修复所有引用。
- 内部工程文档中文为主；根 README 与用户手册维护中英双语且结构/默认值同步；标识符/命令/文件名保持原文。
- 不写个人绝对路径、真实域名/凭据/token；示例统一使用占位值。
- Mermaid 图表尽量简洁可渲染，避免依赖外部绘图工具；表格避免过宽。

## 6. 当前阶段（文档基线）

- 当前仓库处于 **M0 文档基线**：`features.md` 为空（尚无实现）；`roadmap.md` 登记 M1–M6、多机扩展阶段 M7/M8 与 v0.2+ 后续任务。
- 已完成：公开仓库 `DingWH03/RsPanel`、三分支 `develop`/`RC`/`master` 与 rulesets、CI 流水线（`docs/ci.md`）、工作区 skill（`.opencode/skills/rspanel-workflow/SKILL.md`）、多机扩展设计（`docs/multi-host.md` + ADR-0013）、两轮子终端文档评审修复与治理文件。
- 下一步（待维护者评审确认后进入 M1）：按 roadmap `ISSUE-001` 起建立 Cargo workspace、前端工程、基础契约代码并激活 CI 的 Rust/Web 门禁。任何实现开始前先确认文档基线是否需要调整。
