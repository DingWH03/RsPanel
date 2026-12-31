# CI / 分支流水线说明

本文说明 RsPanel 的 GitHub Actions 工作流、触发矩阵、门禁、分支与发布自动化，以及本地复现命令。结构与 `rsTerminal` 保持一致：**develop 日常验证 → RC 候选验证 → master 合入门禁 → v* tag 发布**，并配有可复用 quality/build 工作流与周期性安全扫描。

## 1. 分支与流水线总览

| 工作流文件 | 触发 | 作用 | 产物/门禁 |
|------------|------|------|-----------|
| `.github/workflows/reusable-quality.yml` | `workflow_call` | 文档/版本检查；有 `Cargo.toml` 时执行 Rust 门禁；有 `web/package.json` 时执行前端门禁与 OpenAPI 漂移检查 | 可由三个分支 CI 与 Release 复用 |
| `.github/workflows/reusable-build.yml` | `workflow_call` | Linux 打包矩阵（x86_64 / aarch64；deb/rpm/pacman）；M5 前检测不到 `packaging/build-*.sh` 时输出 notice 并成功跳过；仅当调用方显式启用 `run_smoke` 且构建 deb 时在 runner 安装包并运行 `scripts/smoke.sh`（发布流水线启用，develop/RC/master 不启用） | 打包产物 artifact `rspanel-<arch>`；输出 `built=true/false` |
| `.github/workflows/develop-ci.yml` | push/PR `develop`、手动 | 日常验证：quality + 完整 build（含 deb，不跑安装冒烟） | PR 进入 develop 前检查 |
| `.github/workflows/rc-ci.yml` | PR 到 `RC`、手动 | 发布候选验证：quality + 完整 build（含 deb，不跑安装冒烟） | promotion PR `develop → RC` |
| `.github/workflows/master-ci.yml` | push/PR `master`、手动 | 最终合入门禁：quality + 完整 build（含 deb，不跑安装冒烟）+ 产物校验（存在打包时）+ `gate` | promotion PR `RC → master`；`gate` 作为 Required Check |
| `.github/workflows/release.yml` | push tag `v*` | 校验稳定 tag 在 master 上且与 `VERSION`/CHANGELOG 一致；quality + build；`distro-e2e` 在 Debian 12 / Ubuntu 24.04 / Fedora / Arch systemd 容器验证 deb/rpm/pacman 安装、smoke 与重装升级（x86_64 + aarch64）；生成 SHA256SUMS、可选 GPG 签名、CHANGELOG release notes，创建 GitHub Release draft | 正式发布产物 |
| `.github/workflows/security.yml` | 每周一 06:00 UTC、push/PR `develop/RC/master`、手动 | `detect` 后按需执行 cargo audit、CodeQL（Rust）、pnpm audit | 安全扫描 |
| `.github/dependabot.yml` | 每周一 | cargo / npm(`/web`) / github-actions 依赖更新 PR（分组 minor/patch） | 自动 PR |
| `.github/actions/install-linux-deps/action.yml` | 复合 action | 安装 Linux 构建依赖（build-essential/pkg-config/cmake/clang/libssl-dev/zlib1g-dev/zstd） | 供 quality/build/CodeQL 复用 |

**当前阶段说明（v0.1.0）**：`Cargo.toml`、`web/package.json` 与 `packaging/build-*.sh` 均已落地，quality/build/release 全部门禁已激活；release 仅在 master 上的稳定 tag 触发，并在发布前运行跨发行版/架构 systemd 容器 E2E 后生成 draft Release。

## 2. 分支与保护规则（同 rsTerminal）

- **分支**：`develop`（日常集成/默认开发分支）、`RC`（发布候选）、`master`（可发布稳定分支）。功能/修复/文档 PR → `develop`；promotion PR：`develop → RC`、`RC → master`；发布 tag 仅在 `master` 上创建。
- **合并策略（强制）**：所有 PR（包括功能/修复/文档 PR 与 promotion PR）一律使用 **merge commit** 合并，禁止 squash 与 rebase。仓库设置已关闭 squash/rebase merge，rulesets 的 `allowed_merge_methods` 仅保留 `merge`；`master` 不启用 `required_linear_history`，以保证 `develop → RC → master` 始终保留共同祖先，避免下次 promotion 重放差异/冲突。
- **Rulesets**（仓库设置，与 rsTerminal 对齐）：
  - `Develop Protection`（`refs/heads/develop`）：禁止删除、禁止非快进、限制创建/更新；管理员可按规则绕过（紧急情况需在 PR/记录中说明）。
  - `RC Protection`（`refs/heads/RC`）：禁止删除/非快进；PR 必需（1 个 approve、解决 review thread，仅允许 merge commit）；管理员规则绕过。
  - `Master Protection`（`refs/heads/master`）：禁止删除/非快进；PR 必需（1 个 approve、code owner review、解决 review thread，仅允许 merge commit）；不启用线性历史（合并必须保留 merge commit 祖先关系）；管理员规则绕过。
  - `Release Tag Protection`（`refs/tags/*`）：禁止删除/更新/非快进；要求线性历史；仅管理员可创建/更新/删除。
- **Required status checks（建议配置）**：在分支保护/ruleset 中为 `master` 配置 `Master CI / gate`，为 `RC`/`develop` 配置 `Reusable Quality / quality`；实际 check 名称以首次运行显示的上下文为准。单人维护仓库可通过管理员 bypass 合并，但合并前仍需本地/CI 门禁通过并记录例外。

## 3. CI 门禁内容

### 3.1 文档与版本（始终运行）
- `python3 scripts/check-docs-links.py`：检查全部 Markdown 相对链接与标题锚点（外部链接与代码块忽略）。
- `./scripts/check-version.sh`：`VERSION` 合法性、CHANGELOG 对应版本非空；存在 `Cargo.toml`/`web/package.json` 时校验 workspace/前端版本一致。
- PR 模板检查：文档/ADR/roadmap/CHANGELOG、DCO、生成物与测试说明。

### 3.2 Rust（`Cargo.toml` 存在时）
- `cargo deny check --all-features`（`deny.toml`；临时忽略项及理由见 `deny.toml` 与 [roadmap.md](roadmap.md) §5 A9）
- `cargo fmt --all -- --check`
- `cargo clippy --locked --workspace --all-targets --all-features -- -D warnings`
- `cargo check --locked --workspace --all-targets`
- `cargo test --locked --workspace`（M1 起 SQLite；PostgreSQL/MySQL 集成测试通过后续 job/服务容器补充）
- `RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --no-deps`

### 3.3 Web（`web/package.json` 存在时）
- `pnpm install --frozen-lockfile`
- `pnpm lint`、`pnpm typecheck`、`pnpm test`、`pnpm build`
- `pnpm run generate-api -- --check`（当 `web/scripts/generate-api.mjs` 存在时）：检查 `docs/api/openapi.json` 与生成类型无漂移。

### 3.4 打包与发布
- `packaging/build-deb.sh <arch>`（当 `build_deb` 为 true 且脚本存在）、`build-rpm.sh`、`build-pacman.sh`；产物输出到 `dist/`；CI 验证 `scripts/check-release-assets.sh dist`。
- 构建矩阵：`x86_64`（`ubuntu-24.04`）、`aarch64`（`ubuntu-24.04-arm`）；包在 `rust:1-bookworm`（Debian 12 glibc 2.36）容器内原生编译 deb/rpm/pacman，确保二进制兼容 Debian 12 及更新发行版，前端在宿主机预构建后挂载进容器。
- 安装冒烟（`scripts/smoke.sh`，仅 `release.yml` 在 `run_smoke=true` 且 `build_deb=true` 时于 build job 内执行；develop/RC/master 流水线不执行）：安装 `.deb` 到 runner 主机，临时为 `rspanel-server` 添加 `RSPANEL_APPSTORE_ALLOW_LOCAL=1` systemd drop-in 并重启服务；通过真实 HTTP API 初始化管理员/登录、校验 health/readyz/Agent 概览/安全状态/容器/daemon 配置摘要/网络卷列表/应用源列表、容器删除/镜像清理/拉取确认与参数校验、创建本地 Git 应用源同步/目录/安装（校验 secret 不泄漏）/卸载、自定义 Compose 安全拒绝/生命周期、ACME 请求校验与 Agent `sites.cert_issue` RPC、示例插件包 inspect/安装（unsigned 确认）/启用/RPC/KV/notify/capability/UI ticket+静态 iframe/卸载、审计动作；失败使打包 job 失败。
- 跨发行版/架构发布 E2E（`distro-e2e` job，仅 `release.yml`）：矩阵覆盖 `debian:12`、`ubuntu:24.04`（deb）、`fedora:latest`（rpm）、`archlinux:latest`（pacman，x86_64）/ Arch Linux ARM 官方 rootfs（pacman，aarch64）× `x86_64`（`ubuntu-24.04` runner）与 `aarch64`（`ubuntu-24.04-arm` runner）；每项下载对应架构产物后由 `scripts/distro-e2e.sh` 启动 privileged systemd 容器，安装软件包、启用 `RSPANEL_APPSTORE_ALLOW_LOCAL=1`、重启服务、运行 `scripts/smoke.sh`，随后重装同包并验证 `/readyz` 恢复；任一发行版失败会阻止 `publish` 生成 Release。
- `release.yml` 只在 `vMAJOR.MINOR.PATCH` tag 且位于 `master` 上运行；校验 `scripts/check-version.sh vX.Y.Z`；发布为 draft release，由维护者复核后发布；GPG 签名取决于 `GPG_PRIVATE_KEY` secret 是否存在（未配置时在 release notes/步骤摘要中明确说明）。

## 4. 权限、缓存与安全

- 所有工作流默认 `permissions: contents: read`；仅 release 提升为 `contents: write`，security 增加 `security-events: write`。
- Actions 固定到 commit SHA（与 rsTerminal 相同策略）；Dependabot 每周更新。
- Rust 使用 `Swatinem/rust-cache`，前端使用 `actions/setup-node` 的 pnpm 缓存；依赖锁文件（`Cargo.lock`、`web/pnpm-lock.yaml`）必须提交。
- 不在工作流日志中输出密钥；测试/构建不访问真实外部主机（集成测试使用临时目录/本地服务）。
- `concurrency`：develop CI 取消旧的同 ref 运行；release 不取消进行中的发布。

## 5. 本地复现

```bash
# 文档与版本
python3 scripts/check-docs-links.py
./scripts/check-version.sh

# 安装包冒烟（已安装 .deb 且服务运行；需要 RSPANEL_APPSTORE_ALLOW_LOCAL=1）
bash scripts/smoke.sh

# 跨发行版/架构容器 E2E（需要宿主机 Docker 与匹配架构产物）
./scripts/distro-e2e.sh debian:12 deb x86_64 dist

# 质量门禁
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace
RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --no-deps
cargo deny check --all-features

cd web
pnpm install --frozen-lockfile
pnpm lint && pnpm typecheck && pnpm test && pnpm build
pnpm run generate-api -- --check
```

## 6. 变更注意

- 修改工作流时同步更新本文与 [development.md](development.md) §9、[release-process.md](release-process.md) 与 `.opencode/skills/rspanel-workflow/SKILL.md`。
- 新增必需检查项时同步仓库 rulesets 配置与 PR 模板；不要引入依赖外部付费 runner 的硬性门禁（arm64 使用 GitHub 公共仓库 runner `ubuntu-24.04-arm`，若不可用需在 PR 说明并调整矩阵）。
- 任何 secret（GPG、签名、镜像凭据）仅通过 GitHub repository secrets 注入，不写入仓库。
