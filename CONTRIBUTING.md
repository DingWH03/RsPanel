# Contributing to rspanel

欢迎参与 rspanel！本项目采用**文档驱动开发**：需求、架构、协议与安全边界先形成可评审的文档，再进入实现；实现完成并通过验收后更新功能清单与变更记录。

完整的开发环境、质量门禁、分支与提交规范见 [docs/development.md](docs/development.md)，文档维护规则见 [docs/README.md](docs/README.md)，架构决策见 [docs/adr/README.md](docs/adr/README.md)。

## 入门步骤

1. 阅读 [README.zh-CN.md](README.zh-CN.md)、[docs/architecture.md](docs/architecture.md) 与 [docs/roadmap.md](docs/roadmap.md)。
2. 从 `develop` 拉出分支：`feat/<描述>`、`fix/<描述>`、`docs/<描述>`、`chore/<描述>`。
3. 涉及跨模块边界、协议、数据模型、安全默认值或权限模型的改动，先更新/新增文档与 ADR，再实现代码。
4. 按 `docs/development.md` 运行完整验证门禁，提交时使用 Conventional Commits 并附 DCO 签署（`git commit -s`）。
5. 在 Pull Request 中说明：目标、方案与文档链接、验证命令与结果、未验证的平台/环境、是否涉及数据库迁移或协议变化。

## 提交规范摘要

- 一个提交只做一类事；提交信息示例：`feat(sites): 支持反向代理站点配置校验与回滚`、`docs(adr): 记录 Agent 双进程权限模型`。
- 不提交真实凭据、token、私钥、数据库连接串或个人绝对路径。
- 生成文件（OpenAPI 导出物、OpenAPI 派生的 TypeScript 类型等）不要手改，通过规定的脚本/命令重新生成并一起提交。
- 用户要求先审阅文档或方案时，保持相关修改未提交，待确认后再提交。
- 未经维护者明确要求，不执行 `git push`、创建/合并 PR、打 tag 或发布。

## 文档要求

- 工程文档使用中文，公开入口与用户手册维护中英文双语；标识符、命令、文件名保持原文。
- 架构与设计变更同步更新对应文档与 ADR；用户可见变化同步 `CHANGELOG.md` 与中英文用户文档。
- 功能与计划分离：已完成能力写入 [docs/features.md](docs/features.md)，未完成功能/缺陷/工程任务只写入 [docs/roadmap.md](docs/roadmap.md)，历史过程压缩到 `docs/archive/`（目录在首次归档时创建）。

## 安全与行为

- 安全问题请通过 GitHub Security Advisories 私下报告，不要在公开 Issue 中粘贴真实凭据或可利用细节。
- 参与项目即表示同意遵守基本的尊重与协作规范；详见 [SECURITY.md](SECURITY.md)。
