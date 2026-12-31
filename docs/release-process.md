# 发布流程

本文定义 RsPanel 的版本策略、分支/tag 流程、构建产物（deb/rpm/pacman 与 Agent-only 包）、签名现状、发布检查清单与升级/回滚约定。版本号唯一来源为仓库根目录 [`VERSION`](../VERSION)（同步于 Cargo workspace 与 `web/package.json`）。CI/流水线触发与 rulesets 见 [ci.md](ci.md)。

> 当前对应 v0.1.0 已落地的发布流水线：`release.yml` 在稳定 tag、质量门禁、多架构打包与跨发行版/架构 systemd 容器 E2E 全部通过后生成 draft Release，由维护者复核发布。

## 1. 版本与分支

- **版本号**：Semantic Versioning；0.x 阶段 minor 表示功能迭代，patch 表示修复/安全更新；预发布用 `-rc.N`。发布版本写入 `VERSION`、`Cargo.toml`、`web/package.json` 与 `CHANGELOG.md`（脚本 `scripts/set-version.sh` 在 M1 提供并校验一致）。
- **分支模型**：
  - `develop`：日常集成（默认分支），所有功能/修复/文档经 PR 合入。
  - `RC`：发布候选分支，由 `develop` 的 promotion PR 同步；在 RC 上完成发布验证与修复（修复需同时回合 develop）。
  - `master`：稳定发布分支，由 `RC` 的 promotion PR 同步；仅接受经发布验证的提交。
  - 发布时在 `master` 上打 tag `vX.Y.Z` 并触发/执行发布；三分支发布后 tree 应一致（可用 `git rev-parse <ref>^{tree}` 校验）。
- **合并策略（强制）**：所有 PR（含功能/修复/文档与 promotion PR）一律使用 **merge commit** 合并（`gh pr merge --merge`）；禁止 squash/rebase。仓库已关闭 squash/rebase merge，rulesets 仅允许 merge commit；`master` 不强制线性历史，确保 `develop → RC → master` 共同祖先连续，避免下次 promotion 重放差异/冲突。
- **禁止**：未经维护者明确指令不打 tag、不推送、不创建 Release；不在已发布 tag 上重写历史。

## 2. 发布产物

| 产物 | 说明 |
|------|------|
| `rspanel_<version>_<arch>.deb` | Debian/Ubuntu（amd64/arm64），包含 server/agent/ctl 二进制、systemd units、sysusers/tmpfiles 配置、默认配置模板、前端静态资源（内嵌或 `/usr/share/rspanel/web`） |
| `rspanel-<version>-<rel>.<arch>.rpm` | Fedora/RHEL 系（x86_64/aarch64） |
| `rspanel-<version>-<rel>-<arch>.pkg.tar.zst` | Arch Linux（x86_64/aarch64） |
| `rspanel-agent_<version>_<arch>.deb` / `.rpm` / `.pkg.tar.zst` | M7+ Agent-only 远程安装包（仅 `rspanel-agent` + systemd unit + 注册所需 CA/配置骨架，不含 server/前端） |
| `rspanel-<version>-linux-<arch>.tar.gz` | 便携二进制包（可选） |
| `SHA256SUMS` | 所有产物校验和 |
| `SHA256SUMS.asc`（规划） | GPG 签名（见 §3） |
| Release notes | 从 CHANGELOG 精简生成，包含升级/迁移注意事项与已知问题 |

包内路径约定（详见 [deployment.md](deployment.md)）：

- 二进制：`/usr/bin/rspanel-server`、`/usr/bin/rspanel-agent`、`/usr/bin/rspanel-ctl`
- 配置模板：`/etc/rspanel/server.toml.example`、`/etc/rspanel/agent.toml.example`（不覆盖已有用户配置）
- 状态目录：`/var/lib/rspanel/server`、`/var/lib/rspanel/agent`（由 tmpfiles 创建，属主 `rspanel`）
- 运行时目录：`/run/rspanel`（tmpfiles；agent 创建 socket）
- systemd 单元：`rspanel-agent.service`、`rspanel-server.service`
- 用户/组：`rspanel:rspanel`（sysusers 创建）

## 3. 签名与信任现状

- 产物必须提供 `SHA256SUMS`；GPG 签名、仓库签名与上游发行版仓维护（PPA/COPR/AUR）在首个稳定发布前评估，当前文档标记为**待配置**，发布说明中如实标注签名状态。
- 插件/应用源签名信任根与发布签名体系独立，在插件/应用商店功能中定义（v0.1 插件支持可选签名校验）。

## 4. 打包要求

- 构建可复现：锁定 Rust toolchain（stable 快照于 CI 镜像/日期记录）、Cargo.lock、pnpm-lock.yaml、Node 版本；产物包含构建信息（`--version` 输出 git commit/构建时间/目标三元组）。发布 CI 在 `ubuntu-24.04` / `ubuntu-24.04-arm` 上使用 `rust:1-bookworm`（Debian 12）容器原生构建两种架构，并在 Debian 12、Ubuntu 24.04、Fedora、Arch（arm64 使用 Arch Linux ARM 官方 rootfs）systemd 容器中执行安装→冒烟→重装 E2E。
- 安装脚本（postinst 等）：创建用户/组（sysusers）、通过 tmpfiles 创建 `/run/rspanel`（0750 `root:rspanel`）与 `/var/lib/rspanel` 目录、不覆盖已有配置；**安装后启用（enable）并启动（start）`rspanel-agent` 与 `rspanel-server`**（若未生成 setup token，server 处于安全等待初始化的状态；管理员随后执行 `rspanel-ctl setup-token`）。README 与用户手册的 `systemctl enable --now` 作为检查/兜底命令（幂等）。卸载保留 `/var/lib/rspanel` 与 `/etc/rspanel` 数据与配置（purge 时提示或显式删除）。
- 配置权限：`/etc/rspanel/server.toml` 为 `root:rspanel 0640`（含数据库密码时 0600 或使用 0600 EnvironmentFile）；`/etc/rspanel/agent.toml` 为 `root:root 0600`。
- 升级：停止/重启服务顺序由包脚本处理（先 agent 后 server 启动；升级后重启两者）；数据库迁移在 server 启动时自动执行（保持向后兼容）；失败时保留旧二进制在包管理器缓存便于回滚。
- 包内容检查脚本：列出文件清单、权限（配置文件 0640/0600、socket 由运行时创建）、systemd 单元语法（`systemd-analyze verify`）、在干净容器中安装/卸载冒烟测试。

## 5. 发布前检查清单

- [ ] `VERSION`、`Cargo.toml`、`web/package.json`、`CHANGELOG.md` 版本一致；CHANGELOG 面向用户、简洁、无内部路径/密钥。
- [ ] 质量门禁全部通过：Rust fmt/clippy/test/doc/deny；前端 lint/typecheck/test/build；OpenAPI 与生成类型无漂移；文档链接检查。
- [ ] 三数据库后端迁移/集成测试通过（SQLite 必须；PG/MySQL 至少 CI 通过并记录）；CI 工作流（[ci.md](ci.md)）与 rulesets/required checks 状态已核对。
- [ ] 目标发行版/架构安装与升级冒烟测试通过（`release.yml` 的 `distro-e2e` 矩阵：Debian 12 / Ubuntu 24.04 / Fedora / Arch × x86_64 / aarch64；未覆盖项在发布说明注明）。
- [ ] 安全清单复核：认证/CSRF/权限/Agent UDS/路径/命令/归档/插件/SSRF/默认配置；依赖漏洞无未处理高危项。
- [ ] `features.md` 已更新本版本新增/变更能力；`roadmap.md` 已移除已完成项；ADR 与模块文档同步；用户文档（中英）同步关键行为变化。
- [ ] 默认配置、systemd 单元、tmpfiles/sysusers、打包脚本与文档一致（含安装后自动 enable/start、配置权限、`/run/rspanel` 属组）；`rspanel-ctl doctor`（诊断）可用。
- [ ] 产物构建、校验和生成；在干净环境完成安装→初始化→黄金路径冒烟→卸载/升级验证。
- [ ] Release notes 与已知问题/未验证平台如实列出。

## 6. 发布步骤（目标流程）

1. 在 `develop` 完成版本号与 CHANGELOG 更新（`chore(release): 发布 vX.Y.Z 准备`），提交并验证门禁。
2. 创建 `develop → RC` promotion PR 并合并；在 RC 上完成发布验证与必要修复（同步回 develop）。
3. 创建 `RC → master` promotion PR 并合并；确认三分支 tree 一致。
4. 在 `master` 打 annotated tag `vX.Y.Z`（签名 tag 在签名体系配置后启用），触发发布构建或本地构建产物。
5. 等待 `Release` 工作流完成 quality、多架构打包、release smoke、`distro-e2e`（Debian/Ubuntu/Fedora/Arch × x86_64/aarch64）与 `publish`，校验产物与 SHA256SUMS；任一步失败不得发布。
6. 复核 draft GitHub Release 的 Release notes 与产物后发布；M7+ 额外验证 Agent-only 包注册、证书轮换/吊销与滚动升级/回滚。
7. 发布后：如发现严重问题，发布 patch 版本 `X.Y.Z+1`；撤回/警示流程与旧版本支持策略在发布说明记录。

## 7. 回滚与兼容

- **应用回滚**：重新安装上一版本包；元数据迁移保持向后兼容一个版本周期（扩展-收缩），旧版本可在新 schema 上运行；配置模板新增字段带默认值。
- **数据备份**：发布前提醒用户备份 `/var/lib/rspanel`（尤其主密钥与元数据库）；跨大版本升级按发布说明操作。
- **协议兼容**：Agent 协议/插件 ABI 破坏性变更需提升主版本并新增 ADR；server 与 agent 同包发布，升级时同步重启。

## 8. 版本支持

- v0.x 阶段：最新 minor 获得功能与安全修复；上一 minor 在必要范围内接受安全修复（视资源）；更旧版本建议升级。
- 安全修复发布遵循 [../SECURITY.md](../SECURITY.md) 的披露协调流程。
