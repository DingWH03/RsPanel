---
name: RsPanel Workflow
description: Use for any task in the RsPanel repository (/home/dwh/code/rspanel) — implementation, documentation, architecture/ADR, review, CI, packaging, commits, branches, PRs and releases. Enforces the documentation-driven workflow, Rust+React/TS architecture, non-privileged server + root agent security boundary, multi-host extension contracts, three-branch (develop/RC/master) habits, verification gates and reporting rules.
---

# RsPanel 开发与交付操作指南

本 skill 适用于 `/home/dwh/code/rspanel`（GitHub 公开仓库 `DingWH03/RsPanel`，对外项目名 **RsPanel**；crate/二进制/路径等技术标识符保持小写 `rspanel-*`、`/etc/rspanel` 等）。先读本文件，再按需阅读：

- 文档总索引：[docs/README.md](../../../docs/README.md)
- 产品/用例：[product-requirements.md](../../../docs/product-requirements.md)、[use-cases.md](../../../docs/use-cases.md)
- 架构/详细设计：[architecture.md](../../../docs/architecture.md)、[detailed-design.md](../../../docs/detailed-design.md)
- 多机扩展：[multi-host.md](../../../docs/multi-host.md)、[ADR-0013](../../../docs/adr/0013-multi-host-agent-gateway.md)
- 协议/数据/安全：[protocols.md](../../../docs/protocols.md)、[data-model.md](../../../docs/data-model.md)、[security-model.md](../../../docs/security-model.md)
- 模块设计：[modules/README.md](../../../docs/modules/README.md) 及各模块文档
- 开发/测试/CI/发布：[development.md](../../../docs/development.md)、[testing.md](../../../docs/testing.md)、[ci.md](../../../docs/ci.md)、[release-process.md](../../../docs/release-process.md)、[deployment.md](../../../docs/deployment.md)
- 流程与状态：[iteration-workflow.md](../../../docs/iteration-workflow.md)、[features.md](../../../docs/features.md)、[roadmap.md](../../../docs/roadmap.md)、[adr/README.md](../../../docs/adr/README.md)

## 0. 协作原则与用户习惯

- **文档驱动开发**：需求/问题先登记 `docs/roadmap.md`（`ISSUE-NNN`，不复用历史编号），涉及跨模块边界、协议、数据模型、权限、安全默认值、插件 ABI、并发/性能策略时先更新文档/ADR；实现与文档同一轮同步。用户要求先审阅方案/文档时保持未提交，待确认后再提交。
- **只读评审**：用户只要求评估/检视/梳理时，只读分析，不改业务代码；如明确要求写入文档，只改对应文档并保留待审阅状态。
- **不擅自推送/发布**：只有用户明确要求时才执行 `git push`、创建/合并 PR、打 tag、创建 GitHub Release。默认只做本地 commit（或按用户要求保持未提交）；commit 使用 Conventional Commits 并 DCO 签署（`git commit -s`）。
- **直接汇报**：结论/根因/证据、改动、验证命令与结果、未验证平台、commit/分支状态、待决策项；不夸大验证范围，不编造结果。
- **范围控制**：用户指定范围时不偷偷扩大；发现额外问题登记到 roadmap 并汇报，由用户定优先级。
- **CHANGELOG 风格**：按主题归纳用户可见变化，每条 1–2 句；面向最终用户；不放内部路径/密钥/逐测试细节；当前版本尚未发布时更新 `CHANGELOG.md` 对应 `0.1.0` 章节。
- **品牌命名**：对外展示名统一为 **RsPanel**；技术标识符（仓库/目录 `rspanel`、crate `rspanel-*`、二进制 `rspanel-server`/`rspanel-agent`/`rspanel-ctl`、系统用户/路径 `/etc/rspanel` `/var/lib/rspanel` `/run/rspanel` `/opt/rspanel`、Cookie/头 `rspanel_session`/`X-Rspanel-*`、`rspanel.dev` 域名、包名/DB 文件名/环境变量 `RSPANEL_*`/插件包 `.rspanel-plugin` 等）保持既有小写/约定写法。
- **不手改生成物**：`docs/api/openapi.json`、`web/src/api/generated/**` 等由脚本/CLI 生成（M1 起提供），修改源定义后重新生成并一起提交。
- **当前状态**：v0.1.0 已发布（2026-12-31）；Rust workspace、React 前端、打包/CI/发布流水线与跨发行版/架构 Actions E2E 已落地。后续 v0.2/v0.3（多机、计划任务/备份等）见 `docs/roadmap.md`。
- **工作区环境**：开发机为 Linux arm64（Armbian），Rust 通过 rustup 安装并配置了 TUNA/rsproxy 镜像；`gh` 已登录 `DingWH03`，本机代理端口 7890；网络慢时可使用镜像/代理但不要把个人环境配置写入仓库。

## 1. 架构与安全不变量（必须遵守）

1. **双进程权限边界**：`rspanel-server` 以非特权用户 `rspanel` 运行，只做 Web API/SPA/认证/RBAC/编排/元数据/审计/告警/插件宿主；`rspanel-agent` 以 root 运行，执行受控宿主能力。`rspanel-server` **禁止依赖**特权领域 crate（`host/fs/terminal/pkg/sites/database/container/security`），只能通过 `rspanel-agent-client` + `rspanel-proto` 调用 Agent。`cargo tree -p rspanel-server` 不得出现这些 crate。
2. **Agent 通信**：本地模式仅 UDS `/run/rspanel/agent.sock`（目录 0750 root:rspanel，socket 0660 root:rspanel，`SO_PEERCRED` 校验 UID）；远程模式（[multi-host.md](../../../docs/multi-host.md)）Agent **不监听入站 TCP**，仅主动出站 mTLS WSS 连接控制面 Agent Gateway（7443），由网关多路复用帧承载 RPC/事件/流；不得使用共享静态口令或无 mTLS 裸 TCP。
3. **主机上下文**：所有宿主作用域实体/API/Job/审计/告警/事件/会话必须携带/校验 `host_id`（v0.1 唯一值 `local`）；数据库实例用 `node_id`/`host_id` 表示执行主机、`listen_host` 表示连接地址；控制面元数据不保存受管宿主绝对路径（证书/Stack/数据目录由 Agent 解析并回传 observed）。
4. **单一事实源与路径归属**：元数据（用户/权限/审计/Job/告警/资源登记/插件授权）在 server 元数据库；宿主配置/实际状态在宿主，由 Agent 读写；配置变更遵循“校验→备份→应用→验证→失败回滚”；SSH 等待确认事务必须持久化并在 Agent 启动时恢复/回滚。
5. **权限与审计**：RBAC 权限字符串集中在 `rspanel-core::permissions`（`resource:action`，多机范围 `host_scope` 预留）；路由默认拒绝，服务层补资源级校验；所有写操作与敏感读取（凭据揭示、终端、敏感下载）审计并脱敏；`secrets:reveal` 单独权限。
6. **密钥**：`master.key`（0600 `rspanel`）信封加密 `secrets`（XChaCha20-Poly1305 + AAD + key_version）；Gateway CA 私钥 root 0600 且最小权限访问；密码/TOTP/Token 哈希/加密规则见 `security-model.md` 与 ADR-0011。
7. **Job/实时**：耗时/宿主操作返回 202 + Job；Job 状态机含 `reconciling`、`operation_id`、`fencing_token`，非幂等操作禁止自动重放；Agent 持久化最小操作日志用于对账；SSE 主题 `job/host/alerts/resources/plugins/system`（`host.metrics` 是事件 type，不是 topic）；终端用 WS；`/readyz` 只表示控制面就绪，单主机离线返回 `host_offline` + `host_id`，不影响其他主机。
8. **插件**：WASM Component Model（wasmtime）+ WIT host ABI；默认无权限；`capability:<id>@<all|host:id|group:id>` 主机范围 + 逐次校验用户权限交集；插件 UI 统一 `/plugin-ui/<plugin_id>/<version>/...` + 短期 UI ticket（无 Cookie 依赖）+ `sandbox="allow-scripts"` 无 `allow-same-origin` iframe，桥接以 `event.source === iframe.contentWindow` + pluginId/requestId 校验（不依赖 opaque origin 的 `event.origin`）。
9. **命名/契约统一**：文件能力使用 `files.*`（不是 `fs.*`）；API 前缀 `/api/v1`，应用相关 `/app-stacks` 与 `/app-store/*`；指标命名 `cpu.usage_pct` 等并带语义类型；错误使用 Problem Details 稳定 `code` + `request_id`；OpenAPI 导出物与前端生成类型禁止手改。
10. **配置/打包默认**：`/etc/rspanel/server.toml` root:rspanel 0640（含密码 0600），`agent.toml` root:root 0600；`/run/rspanel` 由 tmpfiles 创建 0750 root:rspanel（不要用会创建 root:root 的 RuntimeDirectory 冲突配置）；安装包启用并启动两个 systemd 服务（首次未生成 setup token 时安全等待初始化）；支持 deb/rpm/pacman、x86_64/arm64、systemd。

## 2. 标准工作流程

1. **确认现场**：`git status --short`、`git branch --show-current`、`git log -5 --oneline --decorate`；检查是否有用户未提交/未推送改动；阅读相关文档与代码（无代码阶段只看文档与 roadmap）。
2. **定位与方案**：先查证据（文档/代码/测试/命令输出），区分事实与推测；多方案/风险/范围不确定时列出选项、收益、风险、工作量，等待用户选择。将任务登记/更新在 `docs/roadmap.md`。
3. **文档先行**：更新对应设计/模块/协议/数据模型/安全文档与必要 ADR；文档索引/交叉引用同步；如果用户要求先审阅，保持未提交。
4. **实现**（M1+）：按模块边界与文档契约实现，优先写测试；生成物用脚本重新生成；不顺手重构无关代码；实现与文档偏离时先改文档/ADR 并评审。
5. **验证**：运行完整门禁（见第 3 节）与相关安全/兼容测试；记录结果与未验证项。
6. **文档收口**：验收通过后将用户能力压缩写入 `docs/features.md` 并从 `docs/roadmap.md` 移除；同步 `CHANGELOG.md`、模块文档与中英用户手册（`docs/user-guide/` + `docs/user-guide/zh-CN/`）；验收摘要可归档 `docs/archive/`。
7. **提交/汇报**：按主题拆分 Conventional Commits，`git commit -s`；汇报结论、证据、改动、验证、未验证项、commit/分支/PR/发布状态。未获明确要求不 push/打 tag/发 Release。

## 3. 验证门禁与本地命令

发布/变更前完整门禁（当前仓库已包含 Rust/Web/打包）：

```bash
python3 scripts/check-docs-links.py
./scripts/check-version.sh
python3 - <<'PY'  # 可选：校验 .github YAML 语法
import yaml, glob
for f in sorted(glob.glob('.github/**/*.yml', recursive=True)):
    yaml.safe_load(open(f, encoding='utf-8'))
    print('OK', f)
PY
```

Rust/Web（CI 见 `docs/ci.md`）：

```bash
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo check --locked --workspace --all-targets
cargo test --locked --workspace
RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --no-deps
cargo deny check --all-features

cd web
pnpm install --frozen-lockfile
pnpm lint && pnpm typecheck && pnpm test && pnpm build
pnpm run generate-api -- --check
```

- 共享 API/核心状态/数据库/安全边界变更必须跑全量 workspace + 前端全量测试与相关安全/迁移矩阵，不用部分测试替代。
- 多机/远程相关变更必须覆盖 `docs/multi-host.md` §12 对应测试（协议帧、证书/注册、fencing/对账、SSH 回滚持久化、主机范围权限等）并注明未验证项。
- 不把未运行/未覆盖的检查写成通过；不注释 `#[allow]` 压制 lint 或跳过门禁，除非写明原因并评审。

## 4. 文档维护矩阵（改动时同步）

| 变更类型 | 必须同步文档 |
|----------|--------------|
| 新功能/模块行为 | 模块文档、architecture/detailed-design（如涉及）、use-cases（如涉及）、features/roadmap、CHANGELOG、中英用户手册 |
| API/错误码/SSE 事件/WS 帧 | protocols、api/README、模块文档、OpenAPI 导出物 + 前端生成类型、契约测试 |
| 数据表/迁移/索引 | data-model、模块数据段、三后端迁移与测试、ADR（重大变更） |
| 权限/认证/主机范围/密钥 | users-rbac、security-model、api/README、protocols、前端权限常量、ADR-0010/0011 或新 ADR |
| Agent 能力/RPC 方法 | protocols、privileged-agent 与对应领域模块、`rspanel-proto`/CapabilityCatalog、契约测试 |
| 多机/远程传输/证书/Job 对账 | multi-host、ADR-0013、architecture、protocols、data-model、security-model、deployment、route 相关模块 |
| 插件 manifest/权限/host ABI/UI 桥 | plugin-system、protocols、security-model、data-model、ADR-0008/0013 |
| 构建/依赖/CI/打包/发布 | development、testing、ci、release-process、deployment、脚本与工作流、本 skill |
| 用户可见行为/默认值/错误提示 | 中英 README/用户手册、ui-guidelines、CHANGELOG、locale 资源（M1+） |

- 文档规则：当前事实看代码/features/architecture/模块文档；未完成工作只放 roadmap（`ISSUE-NNN`）；历史归档只读放 `docs/archive/`；重大决策进 `docs/adr/` 并更新索引。
- 不写死个人绝对路径、真实凭据、token、订阅地址；示例使用占位值；引用相对路径；Mermaid 图优先。
- 中英用户手册结构、关键默认值与命令保持同步（新增/修改一节时两边同时改）。

## 5. Git / 分支 / CI / 发布习惯

- 远端预期：`DingWH03/RsPanel`（public），`origin` 指向该仓库；本地默认开发分支 `develop`。
- 三分支：`develop`（日常集成）→ `RC`（发布候选）→ `master`（稳定发布）。功能/修复/文档 PR 到 `develop`；promotion PR `develop → RC`、`RC → master`；tag `vX.Y.Z` 只在 `master`。分支/标签由 rulesets 保护（见 `docs/ci.md` §2）；管理员可在明确记录的情况下 bypass。
- **合并策略（强制）**：所有 PR（包括功能/修复/文档与 promotion PR）一律使用 **merge commit** 合并（`gh pr merge --merge`），禁止 squash 与 rebase；仓库已关闭 squash/rebase merge，rulesets 仅允许 merge commit，`master` 不启用 required linear history。不要在文档/PR/发布流程中使用 squash/rebase。
- 提交：Conventional Commits + DCO (`git commit -s`)；提交前 `git diff --check`、`git status --short`；不提交真实凭据/个人路径/构建产物/本地配置。
- 版本：`VERSION` 为唯一来源；发布版本与 `Cargo.toml [workspace.package].version`、`web/package.json`、`CHANGELOG.md` 同步；`0.1.0` 已发布，当前开发版本为 `0.1.1`（未发布，待维护者决定发布）。`scripts/check-version.sh [tag]` 校验，`scripts/extract-changelog.sh` 生成 release notes；发布前按 `docs/release-process.md` 清单执行。
- 发布：仅用户明确指令时创建 tag/发布；先走 promotion PR（`develop → RC → master`，merge commit），在 `master` 合并提交上打 annotated tag `vX.Y.Z`；release workflow 必须等 `version-check`、quality、双架构打包、release smoke、`distro-e2e` 全部成功后再生成 draft Release；复核产物/notes 后用 `gh release edit vX.Y.Z --draft=false --latest` 发布，并在 `docs/archive/` 记录 tag/commit/run/产物/未覆盖项。GPG 签名为可选 secret；未配置时在发布说明/步骤摘要中如实标注。
- **禁止在已发布 Release 上移动 tag**；发布前若 Release E2E 失败，可修复→重新 promotion→删除并重建未发布 tag（或提高 patch 版本），每次失败修复都应保留在 commit 与 Actions 历史中。发布后修复只走新 patch 版本。
- 文档/脚本改动同样走 CI（链接检查、版本检查）；GitHub Actions 固定 SHA，权限最小化；新增 secret 只通过仓库 secrets。

## 6. 当前状态与下一步（续作先读）

- 版本：已完成发布版本 `0.1.0`（2026-12-31，tag `v0.1.0` 指向 `master` 提交 `5117a86`）；当前开发版本 `0.1.1`（未发布，0.1 修订版，等待维护者发布指令），Release Actions run `52997613658` 全绿，GitHub Release 已发布（latest）；`develop` 后续包含发布后归档、登录 CSRF 修复与 v0.1.1 版本号更新，后续开发从 `develop` 继续。
- 已实现：单机主机监控、终端/文件、站点/证书/ACME、数据库、容器/Compose/应用商店、安全中心、用户/RBAC/TOTP/API Token、日志/审计/告警、Job/SSE/幂等/fencing、WASM 插件、系统工具箱与三格式安装包；详细清单见 `docs/features.md`，性能/发布记录见 `docs/archive/2026-12-31-v0.1.0-performance.md` 与 `docs/archive/2026-12-31-v0.1.0-release.md`。
- 活跃计划唯一入口：`docs/roadmap.md`（v0.2/v0.3：多机 Agent Gateway、计划任务/备份、运行环境、扩展通知渠道等）；未覆盖/限制见 `docs/roadmap.md` 与用户手册。
- 下一步：按用户优先级推进 v0.2 多机基础与计划任务/备份；发布修复遵循 `v0.1.x` patch 版本与 Actions 验证。
- 已知发布后跟踪项：CodeQL 仍有非阻塞代码扫描提示（多为测试常量/反序列化告警）；`/api/v1/containers/status` p95 受 Docker CLI 探测影响约 423ms；真实公共 ACME 域名、PostgreSQL/MySQL 后端与大表性能回归待验收。

## 7. 迭代实践（v0.1.0 周期沉淀）

### 7.1 发布与跨发行版验证
- **最终兼容性以真实发行版容器为准**：不能在 Ubuntu 24.04 runner 上直接构建 Linux 包就发布——arm64 二进制约需 `GLIBC_2.39`，在 Debian 12 会启动失败。Release 打包固定在 `rust:1-bookworm`（Debian 12 glibc 2.36）容器内原生编译 deb/rpm/pacman；前端在 runner 预构建后挂载；`packaging/common.sh` 必须尊重 `CARGO_TARGET_DIR`。构建缓存用独立 `target-bookworm`。
- **跨发行版 E2E 矩阵**：`release.yml` 的 `distro-e2e` 在系统容器内运行 `scripts/distro-e2e.sh`，覆盖 Debian 12 / Ubuntu 24.04 / Fedora / Arch（x86_64 与 aarch64），每项执行安装 → systemd 服务 active/health → `scripts/smoke.sh` → 重装 → `/readyz` 恢复。Arch aarch64 使用 Arch Linux ARM 官方 rootfs，经 `docker import` 作为本地镜像并跳过 `docker pull`；不能对无 arm64 manifest 的 `archlinux:latest` 做原生 arm64 校验。
- **systemd 容器调试要点**：`--privileged --cgroupns=host -v /sys/fs/cgroup:/sys/fs/cgroup:rw --tmpfs /run --tmpfs /tmp`；安装包 postinst 后先等待 `/healthz` 再做 drop-in/restart，避免首次迁移中途被杀；E2E 失败必须打印 `systemctl status`、`journalctl -u rspanel-*` 与 `docker logs`，否则只看到容器退出码。
- **RPM 重装**：`rpm -Uvh --replacepkgs --nosignature --nodigest`（本地 unsigned 包），首装可用 `dnf install`。

### 7.2 启动/迁移可靠性
- SQLite/PostgreSQL 每个版本的 schema 迁移与 `schema_migrations` 记录必须放在**同一事务**中提交（MySQL DDL 隐式提交只能顺序执行后登记）；任何启动中断/服务重启都不能留下半迁移状态，否则下次启动会出现 `duplicate column` 等不可恢复错误。
- 本周期实际踩坑：Ubuntu x86_64 E2E 在首次迁移时被立即的 systemd restart 中断，留下迁移 5 半执行状态；修复为事务迁移后通过。E2E 脚本同时增加先等健康再重启的串行化。

### 7.3 质量门禁与文档收口节奏
- 功能补齐优先于发布；但每个能力完成即跑完整门禁并推送（网络不稳时用 `git -c http.version=HTTP/1.1 push origin develop` 重试）；发布前再跑一次全量 `cargo test --locked --workspace --jobs 1`、workspace clippy、doc、前端 lint/typecheck/test/build、OpenAPI drift、文档链接/版本检查。
- 性能记录放 `docs/archive/`，必须写明环境（CPU/内存/磁盘/DB）、命令、采样量、实测值、预算对比与**未实测项**；不能把短采样或受并行构建影响的 CPU 数据当作长稳结论。
- 发布前收口：`CHANGELOG.md` 精简为面向用户主题条目（含已知限制）；`README`/`docs/README`/中英用户手册去掉“未发布/规划基线”状态；`features.md`/`roadmap.md` 更新到已发布；release notes 由 `scripts/extract-changelog.sh` 生成；归档 vX.Y.Z 发布验收记录（tag、commit、Actions run、产物、E2E、未覆盖项）。

### 7.4 工具与网络实践
- GitHub API/gh 在弱网下比 git fetch 稳定：tag 可在 master 合并后通过 GitHub API 创建 annotated tag 对象（`git/tags` + `git/refs`）；发布前失败重试可删除未发布 tag 重建；GitHub Actions 轮询可能遇到连接重置，使用短循环+重试并优先 `gh run view --json jobs`。
- 本地/远端 Docker 受网络/权限影响时，不更新或清理宿主现有容器；跨发行版真实 E2E 由 Release Actions 执行。远端主机避雷信息不写入仓库。
- 失败诊断优先级：先看失败 job 日志（`gh api .../actions/jobs/<id>/logs` 或 `gh run view --job <id> --log`），区分代码缺陷、构建环境兼容性与 CI 编排问题；每轮修复尽量合并相关项，减少 RC/master promotion 循环。
