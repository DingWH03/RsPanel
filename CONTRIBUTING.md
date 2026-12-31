# Contributing to RsPanel

欢迎参与 RsPanel！本项目采用**文档驱动开发**：需求、架构、协议与安全边界先形成可评审的文档，再进入实现；实现完成并通过验收后更新功能清单与变更记录。

完整的开发环境、质量门禁、分支与提交规范见 [docs/development.md](docs/development.md)；CI 与三分支/rulesets 说明见 [docs/ci.md](docs/ci.md)；文档维护规则见 [docs/README.md](docs/README.md)；架构决策见 [docs/adr/README.md](docs/adr/README.md)；协作执行 skill 见 [.opencode/skills/rspanel-workflow/SKILL.md](.opencode/skills/rspanel-workflow/SKILL.md)。

## 入门步骤

1. 阅读 [README.zh-CN.md](README.zh-CN.md) / [README.md](README.md)、[docs/architecture.md](docs/architecture.md)、[docs/roadmap.md](docs/roadmap.md) 与工作区 skill。
2. 从 `develop` 拉出分支：`feat/<scope>-<描述>`、`fix/<scope>-<描述>`、`docs/<描述>`、`chore/<描述>`。
3. 涉及跨模块边界、协议、数据模型、安全默认值、权限或主机上下文的改动，先更新/新增文档与 ADR，再实现代码；功能/缺陷登记到 `docs/roadmap.md`（`ISSUE-NNN`）。
4. 按 `docs/development.md` 与 `docs/ci.md` 运行完整验证门禁，提交时使用 Conventional Commits 并附 DCO 签署（`git commit -s`）。
5. 在 Pull Request 中说明：目标、方案与文档/ADR 链接、验证命令与结果、未验证的平台/环境、是否涉及数据库迁移、协议、权限或用户手册变化。

## 分支与 PR 流程

- `develop`：日常集成分支（功能/修复/文档 PR 默认目标）。
- `RC`：发布候选，由 `develop` 的 promotion PR 合入。
- `master`：稳定发布分支，由 `RC` 的 promotion PR 合入；tag `vX.Y.Z` 只在 `master` 上创建。
- **所有 PR 一律使用 merge commit 合并**（含 promotion PR）；禁止 squash/rebase 合并，避免丢失共同祖先导致后续 promotion 冲突。
- 详细规则、必需检查与管理员 bypass 约定见 [docs/ci.md](docs/ci.md) 与 [GOVERNANCE.md](GOVERNANCE.md)。

## 提交规范摘要

- 一个提交只做一类事；提交信息示例：`feat(sites): 支持反向代理站点配置校验与回滚`、`docs(adr): 记录多机 Agent Gateway 设计`。
- 遵循 Conventional Commits，并使用 `git commit -s` 添加 DCO `Signed-off-by`。
- 不提交真实凭据、token、私钥、数据库连接串、订阅地址或个人绝对路径；本地 `config/*.toml` 已在 `.gitignore` 中忽略，只提交 `*.example` / `*.toml.example`。
- 生成文件（`docs/api/openapi.json`、`web/src/api/generated/**` 等）不要手改，通过规定的脚本/命令重新生成并一起提交。
- 用户要求先审阅文档或方案时，保持相关修改未提交，待确认后再提交。
- 未经维护者明确要求，不执行 `git push`、创建/合并 PR、打 tag 或发布。

## 文档要求

- 工程文档使用中文，公开入口与用户手册维护中英文双语且结构/默认值/命令同步；技术标识符保持既定小写形式，产品展示名使用 **RsPanel**。
- 架构与设计变更同步更新对应文档与 ADR；用户可见变化同步 `CHANGELOG.md` 与中英文用户文档。
- 功能与计划分离：已完成能力写入 [docs/features.md](docs/features.md)，未完成功能/缺陷/工程任务只写入 [docs/roadmap.md](docs/roadmap.md)，历史过程压缩到 [docs/archive/](docs/archive/README.md)。
- 提交前至少运行 `python3 scripts/check-docs-links.py` 与 `./scripts/check-version.sh`（M1+ 后按开发指南运行 Rust/Web 全部门禁）。

## 安全与行为

- 安全问题请通过 GitHub Security Advisories 私下报告，不要在公开 Issue 中粘贴真实凭据或可利用细节；见 [SECURITY.md](SECURITY.md)。
- 参与项目即表示同意遵守 [GOVERNANCE.md](GOVERNANCE.md) 与 [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md)。
