# 开发指南

本文定义 RsPanel 的开发环境、仓库布局、分支/提交规范、质量门禁与常见开发流程。贡献入口见 [../CONTRIBUTING.md](../CONTRIBUTING.md)，文档驱动流程见 [iteration-workflow.md](iteration-workflow.md)，CI/三分支流水线见 [ci.md](ci.md)，测试策略见 [testing.md](testing.md)。工作区执行 skill 见 [../.opencode/skills/rspanel-workflow/SKILL.md](../.opencode/skills/rspanel-workflow/SKILL.md)（开始任何开发/文档任务前先读）。

> 当前处于文档基线阶段，代码目录尚未创建；文中命令为 M1 起的目标约定，实际脚本落地后更新本文。

## 1. 工具链与依赖

| 工具 | 版本要求 | 用途 |
|------|----------|------|
| Rust | 滚动最新 stable，edition 2024（`rust-toolchain.toml` 固定 channel = stable + rustfmt/clippy） | 后端、Agent、Gateway、领域 crate、CLI |
| Node.js | 22 LTS 或更新 LTS（`web/package.json` engines 固定） | 前端构建与测试 |
| pnpm | 9+（`packageManager` 固定） | 前端依赖管理（禁止混用 npm/yarn 锁文件） |
| systemd / Linux | Debian/Ubuntu、Fedora/RHEL 系、Arch；x86_64/arm64 | 运行时与集成测试 |
| Docker（可选） | 仅开发/测试用于 PostgreSQL/MySQL 集成测试与发行版容器 | 不作为运行面板本体的硬依赖 |
| 其他 | `git`、`curl`、`python3`（脚本辅助） | 通用 |

- Rust 依赖统一在 workspace 根 `Cargo.toml` 的 `[workspace.dependencies]` 管理版本；禁止各 crate 随意使用不同主版本。
- 新增依赖需在 PR 说明用途，并通过 `cargo deny`/`cargo audit` 与许可证检查；前端新增依赖同样需说明并更新 lockfile。
- 内网/中国大陆网络可配置 cargo/rustup 镜像（个人环境；不写入仓库配置）。

## 2. 仓库布局

```text
.
├── crates/                     # Rust workspace（见 architecture.md §3；含 M1 起的 server/agent/领域 crate 与 M7 的 gateway）
├── web/                        # React + TS 前端
├── config/                     # 配置模板（*.toml.example；真实 config/*.toml 被 .gitignore 忽略）
├── docs/                       # 工程文档、ADR、API、模块、归档与用户文档
├── packaging/                  # deb / rpm / pacman、agent-only 包、systemd、sysusers、tmpfiles
├── scripts/                    # 文档/版本/发布校验与开发辅助脚本（check-docs-links.py、check-version.sh 等）
├── .github/                    # CI 工作流、composite actions、CODEOWNERS、dependabot、Issue/PR 模板
├── .opencode/skills/           # 工作区开发 skill（rspanel-workflow）
├── Cargo.toml / Cargo.lock     # M1 建立
├── rust-toolchain.toml / deny.toml
├── VERSION                     # 版本号唯一来源
├── CHANGELOG.md
├── CONTRIBUTING.md / GOVERNANCE.md / SUPPORT.md / SECURITY.md / CODE_OF_CONDUCT.md
└── LICENSE
```

当前为文档基线：`docs/`、治理/CI/config 模板、`scripts/` 校验脚本与工作区 skill 已存在；`crates/`、`web/` 与打包构建脚本自 M1 建立。

## 3. 分支与提交

- **分支模型**：`develop`（日常集成，默认开发分支）→ `RC`（发布候选）→ `master`（稳定发布）；功能/修复/文档分支从 `develop` 拉出，经 PR 合并回 `develop`；发布时 promotion PR 同步分支并打 tag（详见 [release-process.md](release-process.md)、[ci.md](ci.md) 与 rulesets 说明）。`RC`/`master`/tag 受保护，管理员例外需记录。
- **合并策略（强制）**：所有 PR（含功能/修复/文档与 promotion PR）必须使用 **merge commit** 合并（`gh pr merge --merge`），禁止 squash 与 rebase；仓库 `allow_squash_merge=false`、`allow_rebase_merge=false`，rulesets 仅允许 merge commit，且 `master` 不启用线性历史。禁止用 squash/rebase 造成 `RC`/`master` 丢失共同祖先。
- **分支命名**：`feat/<scope>-<描述>`、`fix/<scope>-<描述>`、`docs/<描述>`、`refactor/...`、`chore/...`。
- **提交规范**：Conventional Commits，例如 `feat(sites): 支持配置校验失败自动回滚`、`fix(agent): 拒绝越界符号链接`、`docs(adr): 记录 WASM 插件沙箱边界`；一个提交只做一类事，不混入无关格式化；使用 DCO 签署 `git commit -s`（`Signed-off-by`）。
- **提交前检查**：`git diff --check`、`git status --short`/`git status --ignored --short`（确认本地 `config/*.toml`、`.env*` 未被暂存）；不提交真实凭据、token、私钥、数据库连接串、个人绝对路径、生成物（除约定的 OpenAPI/生成类型外）。
- **不擅自推送/发布**：未经维护者明确要求，不执行 `git push`、创建/合并 PR、打 tag 或发布；用户要求“先审阅文档/方案”时保持修改未提交。

## 4. 质量门禁

### 4.1 Rust

```bash
cargo fmt --all -- --check
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
cargo deny check          # 许可证/公告/来源/重复（M1 配置 deny.toml）
```

- 存储后端测试按 feature 运行：SQLite 默认；PostgreSQL/MySQL 使用环境变量 DSN 指向测试容器（见 [testing.md](testing.md)）。
- 禁止无理由 `#[allow(...)]` 压制 lint；必要例外需注释原因并尽量局部化。
- `unsafe` 代码默认禁止；确需使用时必须集中封装、写明安全性注释、评审通过并在文档登记。

### 4.2 前端

```bash
cd web
pnpm install --frozen-lockfile
pnpm lint
pnpm typecheck
pnpm test
pnpm build
```

### 4.3 契约与文档

```bash
# 当前文档基线即可运行
python3 scripts/check-docs-links.py
./scripts/check-version.sh

# M1+ 导出/生成链路
cargo run -p rspanel-ctl -- export-openapi --output docs/api/openapi.json
pnpm --dir web run generate-api -- --check
```

- 修改 API/RPC/事件/权限/数据模型时，同一 PR 同步：代码、`rspanel-proto` schema、`docs/api/openapi.json`（导出物）、前端生成类型、对应模块文档、必要 ADR、`CHANGELOG.md` 或 `roadmap.md`。
- 文档目录规则与索引维护见 [README.md](README.md)（文档索引）。

## 5. 数据库迁移流程

1. 修改逻辑模型文档（[data-model.md](data-model.md)）并评审。
2. 在 `crates/rspanel-storage/migrations/{sqlite,postgres,mysql}/` 新增同编号迁移（`NNNN_<name>.sql`；三后端逻辑一致）。
3. 更新仓储 trait 与三后端实现/查询；补充迁移从空库与旧版本升级测试。
4. 遵守扩展-回填-收缩规则：不直接删列/改类型；批量回填放后台任务；SQLite 注意索引创建与写锁时间。
5. CI 运行三后端迁移测试；本地可用 Docker 启动 PG/MySQL 测试实例。

## 6. 本地开发流程（M1 起）

```bash
# 1) 准备后端配置（config/*.toml 已在 .gitignore 忽略，勿提交真实密钥）
cp config/server.toml.example config/server.toml
cp config/agent.toml.example config/agent.toml

# 2) 启动（开发模式：agent 需要 root 或使用 mock/开发环境；建议在容器/虚拟机中开发 agent）
sudo target/debug/rspanel-agent --config config/agent.toml &
target/debug/rspanel-server --config config/server.toml --web-root web/dist

# 3) 前端热更新（另开终端）
cd web && pnpm dev   # Vite dev server 代理 /api 到 127.0.0.1:7080

# 4) 初始化管理员
sudo target/debug/rspanel-ctl setup-token
```

- 开发环境可在受控 VM/容器中运行 Agent（集成测试用 systemd 容器）；**不要在生产主力机上随意用开发构建执行系统变更**。
- Mock/测试：使用 fake Agent 或 `rspanel-agent` 的测试能力开关（仅 debug/feature）验证 server 逻辑；领域 crate 通过 trait 注入 fake 系统适配器做单测。

## 7. 生成物与禁止手改清单

| 生成物 | 生成方式 | 说明 |
|--------|----------|------|
| `docs/api/openapi.json` | `rspanel-ctl export-openapi` | 后端 OpenAPI 导出物，与代码同 PR 提交 |
| `web/src/api/generated/**` | `pnpm --dir web run generate-api` | 由 OpenAPI 生成的 TypeScript 类型/客户端 |
| 数据库迁移校验文件（如 `.sqlx` 离线缓存若采用） | 对应工具生成 | 若使用 `sqlx::query!` 宏需同步；当前约定优先运行时查询 + 仓储测试，避免多后端离线缓存复杂度 |

生成物不得手工编辑；如生成结果异常，修正源定义/工具后重新生成。

## 8. 代码与设计约定

- **模块边界**：遵守 [architecture.md](architecture.md) §3 依赖方向；`cargo tree -p rspanel-server` 不得出现特权领域 crate。
- **错误处理**：库/服务返回 `Result<T, E>`（`thiserror` 定义领域错误），禁止 `unwrap/expect`（测试与启动期不可恢复初始化例外并注明）；对外只暴露 Problem Details/协议错误码，不泄露内部路径/SQL。
- **日志**：`tracing` 结构化字段；不记录密码/token/私钥/Cookie/Authorization；参数摘要脱敏；避免在热路径打印大对象/高频 debug。
- **时间/ID/分页/权限**：统一使用 `rspanel-core`/`rspanel-proto` 提供的类型与常量，禁止自建格式。
- **阻塞操作**：文件 IO、归档、外部命令、数据库迁移/大查询放阻塞线程池/`spawn_blocking`，不阻塞 async 运行时。
- **命令执行（Agent）**：必须走统一 `CommandRunner`（参数数组、受控 env、超时、输出上限、kill-on-drop）；禁止 shell 字符串拼接与路径拼接执行。
- **路径安全**：文件/站点/数据库/容器涉及宿主路径一律经 `rspanel-fs` 能力校验工具。
- **前端**：严格 TypeScript；不手写 fetch 端点；组件不直接拼接用户 HTML；错误码映射本地化；重组件懒加载。
- **文档**：模块/接口/权限/安全默认值变化同步更新文档与 ADR；不要留下与实现矛盾的声明。

## 9. CI 流水线

已按 rsTerminal 模式落地 `.github/workflows/`：`reusable-quality.yml`、`reusable-build.yml`、`develop-ci.yml`、`rc-ci.yml`、`master-ci.yml`、`release.yml`、`security.yml`，配套 `.github/actions/install-linux-deps`、Dependabot、CODEOWNERS、Issue/PR 模板与仓库 rulesets。完整触发矩阵、门禁、权限/缓存策略、当前文档基线下的跳过逻辑与本地复现命令见 [ci.md](ci.md)。

- 当前（无 `Cargo.toml`/`web/package.json`/打包脚本）始终运行 docs 链接/锚点检查与版本一致性检查；Rust/Web/打包步骤按存在性自动激活。
- M1 起质量门禁包含 Rust fmt/clippy/check/test/doc/deny、Web lint/typecheck/test/build 与 OpenAPI 生成漂移；M5 起打包矩阵（x86_64/arm64 deb/rpm/pacman）；release 仅在 `v*` tag（master 上）触发。
- 目标平台矩阵与测试策略见 [testing.md](testing.md) 与 [release-process.md](release-process.md)。

## 安装包冒烟

`scripts/smoke.sh` 在已安装 `.deb` 并运行 `rspanel-server`/`rspanel-agent` 的主机上执行端到端 API 冒烟（认证初始化、Agent、容器 daemon 配置/网络卷列表与确认参数校验、应用商店本地源同步/目录/安装卸载、自定义 Compose 校验与生命周期、ACME 校验、示例插件安装/启用/RPC/UI 托管/卸载、审计）；CI 仅在发布流水线（`release.yml`）通过 `run_smoke=true` 在 `reusable-build` 打包 job 中自动执行；develop/RC/master 流水线不跑安装冒烟。执行时需为 server 设置 `RSPANEL_APPSTORE_ALLOW_LOCAL=1` 测试环境变量。
