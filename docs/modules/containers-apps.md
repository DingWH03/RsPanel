# 容器与应用商店模块（containers-apps）

> 实现状态（v0.1.0 未发布）：已实现 Docker 探测与受控安装引导、容器列表/启停重启、镜像列表与应用模板预览接口/页面；Compose Stack 应用、网络/卷、日志/统计/exec 与完整应用部署待完成。应用商店采用**独立官方仓库 + 用户自定义 Git 仓库源**设计（见 [app-store-repository.md](../app-store-repository.md) 与 ADR-0014），当前代码仍为内置预览占位，仓库格式/多源同步/签名与安装按 ISSUE-045 / ISSUE-013（N3-4）实现。

## 1. 职责与边界

- **容器管理**：探测/引导安装 Docker 引擎；管理容器（列表/启停/重启/删除/日志/资源统计/exec 终端）、镜像（列表/拉取/删除）、网络、卷；管理 Compose stack（部署、更新、启停、删除）。
- **应用商店**：声明式应用模板（manifest + compose 模板 + 变量 schema + 图标/说明）的索引、校验、渲染、安装/升级/卸载/状态；受管 stack 目录与数据保留策略。应用模板不硬编码在主页，官方仓库独立维护（建议 `DingWH03/rspanel-appstore`），同时作为模板参考实现；管理员可添加自己的 Git 仓库 HTTPS 链接作为应用源。外部仓库内容只当数据校验，不执行脚本；完整仓库格式、信任模型、同步缓存与 API 见 [app-store-repository.md](../app-store-repository.md)。
- **实现**：Agent 侧 `rspanel-container`（Docker API via `bollard`、`docker compose` CLI、模板渲染与校验、受管目录）；Server 侧登记（`app_stacks`、`app_stack_variables`）、Job 编排、审计与权限。
- **主机作用域**：容器/stack/应用实例均属于目标 `host_id`（v0.1 仅 `local`）；唯一约束 `(host_id, name)`；stack 工作目录由 Agent 按自身配置解析并在 `observed_json` 回传，控制面不保存 `work_dir`；所有 API/RPC/审计/事件带 `host_id`。
- **不负责**：Kubernetes、Podman（后续可做适配器）、任意 docker run 自由表单（v0.2 再评估）、远程容器主机（多机阶段 M7/M8 随主机上下文扩展）。

## 2. Docker 引擎管理与能力探测

- 探测项：`docker` CLI、Docker daemon socket（`/var/run/docker.sock`）可访问性、版本、`docker compose` 插件可用性、cgroup v2、存储驱动（信息摘要）。
- 安装引导：`containers.install_engine` Job（通过 `rspanel-pkg` 安装发行版 `docker`/`docker.io`/`moby` 等包名，按发行版适配；启用并启动服务；校验 `docker info`）。若发行版仓库包名差异导致无法安装，返回明确错误与手动指引，不静默失败。
- 未安装/daemon 未运行：API 返回 `dependency_missing`/`service_unavailable` 并在 UI 展示引导按钮；不影响面板其他模块。
- 镜像加速（registry mirrors）仅作为显式设置项：修改 `/etc/docker/daemon.json` 属高风险配置（备份/校验 JSON/重启 docker/失败回滚），v0.1 可作为设置页功能预留（默认不做）。

## 3. 容器管理设计

### 3.1 容器

- 列表：`containers.list`（`all?: bool`，分页/过滤）返回 id（短）、name、image、state、status、ports、created、labels；不返回 env 敏感值（或仅返回键名）。可通过 Docker labels 识别 RsPanel 管理的 stack（`com.docker.compose.project=rp_<id>`）。
- 操作：`start/stop/restart/kill/pause/unpause/remove`（remove 需 `force`/确认参数）；操作前校验容器存在/状态，返回结构化错误；`remove` 写审计。
- 日志：`containers.logs`（`tail` 默认 200、`since`、`timestamps`、`follow` 流式）→ server 经 SSE/WS 转发（v0.1 采用一次性尾部 + 可选 follow 流）；限制单次字节/行数；日志内容仅授权用户可读。
- 资源统计：`containers.stats`（一次性采样 CPU/内存/网络/块 IO）用于详情页；流式周期刷新由前端轮询/SSE 实现。
- exec 终端：`containers.exec` 创建进入容器的交互会话（通过 Docker API exec/hijack），复用终端 WS 协议；需要 `containers:manage` + `terminal:use` 权限并校验目标主机范围；审计记录 `host_id`/容器 ID/命令壳（默认 `sh`，可回退 `bash`）。
- v0.1 以 Compose stack 与应用模板为主（更安全可复现）；不提供自由单容器创建表单（单容器创建列入 roadmap v0.2+）。

### 3.2 镜像/网络/卷

- 镜像：列表（id/tags/size/created）、拉取（`containers.images.pull` Job，支持进度流/取消/超时）、删除（需确认，校验被容器引用）。
- 网络：列表/创建/删除（内置网络保护，删除前检查使用中）；v0.1 仅基础管理。
- 卷：列表/创建/删除（删除需确认，提示数据丢失）；不直接浏览卷内容（可通过容器/exec 或后续功能）。
- 所有删除操作要求确认字段并审计。

## 4. Compose Stack 设计

- 受管目录：由 Agent 按自身配置解析（默认 `/opt/rspanel/stacks/<stack_id>/`，M7+ 按主机配置可不同）：包含 `compose.yaml`（模板渲染或用户导入）、`.env`（敏感值 0600，或由 Agent 调用时注入临时文件）、`meta.json`（stack 元数据/模板版本/哈希）。项目名固定 `rp_<stack_id>`。控制面只登记逻辑 ID/状态/`observed_json`，不存 `work_dir` 绝对路径。
- 操作接口（`containers.stacks.*` 由 Agent 执行）：
  - `stacks.list/status`：通过 `docker compose -p <project> -f <file> ps --format json` 或 Docker API labels 获取状态；`config_hash`。
  - `stacks.apply`：写入/替换 compose 与 env（备份旧文件）→ `docker compose config` 校验（解析 YAML、拒绝未知危险字段/非法挂载策略）→ `pull`（可配置 `--quiet`/进度）→ `up -d --remove-orphans`（或 `--no-recreate` 视变更）→ 健康检查（查询容器状态/可选暴露端口探测）→ 成功返回。
  - `stacks.down`：`docker compose down`（默认不删卷）；`stacks.remove`：down 后删除 stack 目录/登记，删除卷需显式确认（`remove_volumes` + confirm name）。
  - `stacks.logs`：指定 service 的日志尾部/跟进。
- **校验**：compose YAML 解析为结构体后验证：顶层服务映射；**v0.1 仅允许预构建镜像，不支持 `build` 上下文**；端口映射格式；卷挂载路径（内置模板禁止挂载 `/var/run/docker.sock`、`/`、`/etc` 等敏感宿主路径，只允许受管数据目录或具名卷）；**拒绝 privileged 与 cap_add**；用户导入 compose 同样走校验，支持范围与内置模板一致（不符合返回 `422 validation_failed`/`409` 说明，需高级功能的部署列入 v0.2+ 评估）。
- **状态与漂移**：记录 compose 哈希；若用户手动改文件导致哈希不一致，显示 `drifted` 并允许重新 apply/恢复受管文件。

## 5. 应用模板与商店

### 5.1 模板结构

```text
templates/<app_id>/<version>/
├── manifest.yaml        # id, name, version, description, icon, categories, min_rspanel_version,
│                        # variables schema, ports, volumes, healthcheck, changelog/links
├── compose.yaml.tmpl    # 严格模板语法（变量插值 + 条件/循环有限能力，禁止任意代码）
└── README.md            # 可选说明（Markdown 渲染需净化）
```

`manifest.yaml` 示例（示意）：

```yaml
id: example-app
name: Example App
version: 1.2.3
description: Example self-hosted application
categories: [tools]
min_rspanel_version: "0.1.0"
variables:
  - key: port
    label: HTTP Port
    type: port
    default: 8080
    required: true
  - key: admin_password
    label: Admin Password
    type: secret
    required: true
    min_length: 12
  - key: timezone
    type: string
    default: "UTC"
    pattern: "^[A-Za-z0-9_/+.-]+$"
ports: [80]
volumes: ["data:/var/lib/example"]
healthcheck:
  type: container_state
  service: app
```

- 变量类型：`string`、`number`、`boolean`、`port`、`select`、`secret`（脱敏存储引用）；校验：必填、默认值、范围/长度/正则/枚举、端口冲突预检、路径变量限制在受管数据目录内。
- 渲染：固定模板引擎（如 minijinja 受限环境或自研简单模板，只允许变量替换与 `{% if %}` 等安全子集，禁止访问文件/环境）；输出 compose.yaml 再次经结构校验；变量转义防 YAML 注入（secret 值作为 `.env`/环境注入而非直接内联到 YAML 结构字段；或使用 YAML 安全序列化）。
- 数据目录：模板声明命名卷或受管绑定目录（如 `/opt/rspanel/stacks/<stack_id>/data/...`）；卸载保留数据目录/卷，删除需显式确认。

### 5.2 应用源、签名与同步

- **独立官方仓库**：官方商店仓库（建议 `DingWH03/rspanel-appstore`）包含 `rspanel-store.yaml`、`index.json`、`rspanel-store.sig`、`templates/<app_id>/<version>/`、schema 与校验脚本；同时作为用户 fork 模板。仓库格式、manifest/index 字段、模板占位符语法与签名格式见 [app-store-repository.md](../app-store-repository.md)。
- **多源与 URL**：server 维护 `app_sources`/`app_source_snapshots`/`app_catalog_cache`；默认种子 `official` 源指向官方 Git 仓库并可配置镜像 URL；管理员可添加自定义 Git HTTPS URL + 可选 ref（分支/标签/提交），仅允许 HTTPS，禁用 hooks/submodule/危险 Git 协议，私有仓库凭据只通过 `secrets` 表引用。
- **信任模式**：官方源固定内置 Ed25519 指纹；自定义源 `pinned_key`、`tofu`（首次同步后待管理员确认指纹）或显式 `allow_unsigned`（持续警告）。签名覆盖 `index.json`，索引列出每个模板文件的 SHA-256；同步固定 commit SHA 与哈希，失败保留旧 `active` 快照。
- **同步 Job**：`app-store.sync` 在临时目录拉取/校验/解析全部 manifest 与 Compose 模板安全约束后原子切换快照；套用大小/文件数/超时限制；同步/信任/凭据操作写审计与脱敏日志。
- 安装（`apps.install` Job，kind 亦可复用 `containers.stacks.apply`）：锁定已信任的 `active` 快照（`source_id`/`app_id`/`version`/commit/hash）→ 校验 manifest/version/min_rspanel_version → 校验变量（secret 加密存储，生成/密码框）→ 预检端口/磁盘/镜像可达性 → 受限模板渲染 Compose（secret 仅 `.env` 0600）→ 调 Agent stack apply（创建目录、写文件、compose config 校验、pull/up）→ 健康检查 → 写 `app_stacks`/变量登记（含源/快照/哈希）；失败按策略回滚（down 并保留日志/数据目录供排查；不删除数据）。
- 升级：仅允许同一 `source_id` + `app_id` 更高版本；检查变更说明/变量 schema 兼容（新增必填变量需用户填写）；备份 compose/数据（模板声明迁移说明），执行 apply；失败保留旧版本状态/日志，必要时回滚旧 compose 文件。
- 卸载：默认 `stacks.down`（保留数据卷/目录）+ 标记未安装/移除登记；删除数据卷需二次确认应用名。
- **动作扩展**：v0.1 模板仅支持内置安全动作 `restart`（start/stop/up/down 由 stack 生命周期操作覆盖），不支持模板内任意宿主脚本或自定义 lifecycle hook；v0.2+ 通过 WASM 插件/受控 hook 评估扩展。

## 6. Agent RPC 方法与浏览器 API

**Agent RPC（命名空间 `containers.*`）**：`containers.capabilities`、`containers.status`、`containers.install_engine`、`containers.list`、`containers.action`、`containers.logs`、`containers.stats`、`containers.exec_open`（WS 流）、`containers.images.list/pull/remove`、`containers.networks.list/create/remove`、`containers.volumes.list/create/remove`、`containers.stacks.list/status/apply/remove/down/logs`。

**浏览器 API**

| 方法与路径 | 权限 | 说明 |
|------------|------|------|
| `GET /api/v1/containers/status?host_id=` | `containers:read` | 引擎能力/状态（目标主机） |
| `POST /api/v1/containers/engine/install` | `containers:manage` | 安装 Docker 引擎（必填 `host_id`；202 Job） |
| `GET /api/v1/containers?host_id=` / `{id}` | `containers:read` | 容器列表/详情 |
| `POST /api/v1/containers/{id}/actions` | `containers:manage` | start/stop/restart/kill/pause/unpause（含 `host_id`；202/同步） |
| `DELETE /api/v1/containers/{id}` | `containers:manage` | 删除（确认/force 参数） |
| `GET /api/v1/containers/{id}/logs?tail=&since=` | `containers:read` | 日志尾部 |
| `GET /api/v1/containers/{id}/stats` | `containers:read` | 资源统计快照 |
| `POST /api/v1/containers/{id}/exec` | `containers:manage` + `terminal:use` | 创建 exec 终端（含 `host_id`；返回 ws_url） |
| `GET /api/v1/ws/terminal/{session_id}` | `terminal:use` | 复用终端 WS（会话绑定 host_id 与容器关联） |
| `GET /api/v1/images?host_id=` / `POST /images/pull` / `DELETE /images/{id}` | `containers:read` / `containers:manage` | 镜像列表/拉取（202 Job）/删除（均带 `host_id`） |
| `GET/POST/DELETE /api/v1/networks`、`/api/v1/volumes` | `containers:read` / `containers:manage` | 网络/卷管理（删除需确认；带 `host_id`） |
| `GET /api/v1/app-stacks` / `{id}` | `apps:read` | stack 列表/详情（支持 `?host_id=`；含 `host_id`、模板信息与状态） |
| `POST /api/v1/app-stacks` | `apps:manage` | 自定义 compose 部署（必填 `host_id`；202 Job；先校验） |
| `POST /api/v1/app-stacks/{id}/actions` | `apps:manage` | `up/down/restart/reapply`（202） |
| `DELETE /api/v1/app-stacks/{id}` | `apps:manage` | 卸载/删除（`remove_volumes`/确认） |
| `GET /api/v1/app-store/sources` / `POST` | `apps:read` / `apps:manage` | 应用源列表/添加自定义 Git 仓库源（URL/ref/trust_mode/可选凭据引用） |
| `PATCH/DELETE /api/v1/app-store/sources/{id}` | `apps:manage` | 修改/删除源（缓存清理；凭据不回显） |
| `POST /api/v1/app-store/sources/{id}/sync` | `apps:manage` | 触发 `app-store.sync` Job（202）；固定 commit 快照、校验签名/哈希/模板 |
| `POST /api/v1/app-store/sources/{id}/trust` | `apps:manage` | TOFU 模式确认待信任指纹并激活快照 |
| `GET /api/v1/app-store/catalog` | `apps:read` | 查询已启用/已信任源的目录（支持 source_id/q/category；含来源、签名状态、版本） |
| `GET /api/v1/app-store/catalog/{source_id}/{app_id}` | `apps:read` | 应用详情（版本/manifest 变量/README/哈希与快照信息） |
| `POST /api/v1/app-store/install` | `apps:manage` | 安装应用（必填 `host_id`、`source_id`、`app_id`、`version` + 变量；202 Job） |
| `POST /api/v1/app-store/install/{stack_id}/upgrade` | `apps:manage` | 升级到同一源/应用更高版本（202 Job） |

> 权限边界固定：底层 Docker 资源使用 `containers:read/manage`；`app-stacks` 与应用商店统一使用 `apps:read/manage`（安装/升级/操作 stack 时由 server 以 `apps:manage` 校验并对 Agent 发起容器编排；不再做“或”组合/双重可选）。应用源同步/信任/安装/升级均写审计；SSE `resources` 事件 `app_source.synced`/`app_stack.status`。

- 事件：`resources: container.status`（低频状态变化/操作完成）；Job 事件用于拉取/部署进度与日志。
- 审计：`containers.action/remove/exec/install_engine/images.pull/remove/networks.*/volumes.*/stacks.apply/down/remove`、`apps.install/upgrade/uninstall`（均记录 `host_id`）。

## 7. 安全约束

- 所有 Docker/Compose 操作在 Agent 内完成；server 不直接连接 Docker socket（非特权用户不应加入 docker 组）。
- Compose 校验与受管目录：拒绝通过 stack 名称/路径穿越写任意宿主路径；工作目录由 Agent 固定在受管根；挂载路径仅允许受管数据目录或具名卷；v0.1 内置模板与用户导入 compose 均拒绝敏感宿主挂载（`docker.sock`、`/`、`/etc` 等）、privileged 与 cap_add（更高级特性列入 v0.2+ 评估）。
- 镜像拉取与运行：不在错误/日志中暴露私有 registry 凭据；后续支持 registry 登录时凭据加密（v0.2）。
- 外部模板/远程应用源（ADR-0014）：仅 HTTPS Git 仓库，禁用 hooks/系统配置/submodule/危险协议；固定 commit 快照与文件 SHA-256；官方固定 Ed25519 指纹、自定义源 pinned_key/TOFU 确认或显式未签名警告；仓库只读数据不执行脚本；仓库快照/单文件/模板大小/文件数/超时限制；失败保留旧缓存；secret 不进入 compose 明文或 Job 参数/日志。
- exec/终端：需组合权限、审计、超时与空闲断开；容器日志尾部限长。
- 删除操作确认与数据保留默认值（不自动删卷/数据目录）。

## 8. 异常与边界

- Docker daemon 未运行/权限问题：`dependency_missing`/`service_unavailable`，保留容器登记展示与引导。
- 镜像拉取失败/超时/取消：Job 失败/取消，清理临时状态；stack 保持旧版本。
- compose 校验失败：不落盘替换现行文件；返回行号/字段错误。
- 端口冲突/磁盘满/卷被占用：预检并返回结构化错误；失败回滚已启动的部分容器（`down` 或旧版本恢复）并保留日志。
- 删除卷/数据需确认；被引用镜像/网络/卷删除返回 `conflict` 并说明引用者。
- 日志/统计读取超时：返回部分数据/错误，不阻塞其他请求。

## 9. v0.1 验收要点

- Docker 安装引导（环境允许的发行版）、容器/镜像/网络/卷管理、日志/统计/exec 端到端验证。
- Compose stack 部署、更新、停止、删除与失败回滚测试；模板变量校验与 YAML 注入测试。
- 独立官方商店仓库提供至少 2–3 个示例模板（如 Nginx 静态示例、Redis/PostgreSQL）；官方源与至少一个用户自定义 Git 仓库源同步/签名信任/安装卸载流程验证；同步失败保留旧快照。
- 权限/审计/确认字段/敏感挂载与 privileged 拒绝测试通过；持久化数据默认保留行为验证。

## 10. 后续规划

- 应用仓库格式/多源同步/签名信任已纳入 ISSUE-045（N3-4）；模板升级迁移动作（受限/WASM/受控 hook）、自定义单容器创建、镜像仓库凭据管理、registry mirror 管理、Compose 项目日志流式/SSE、Podman 适配、应用备份集成列入后续 roadmap v0.2+。
- 多机：容器/stack 操作按 `host_id` 路由到目标主机 Agent（M7+ 经 Gateway 流），单主机离线返回 `503 host_offline` 且不影响其他主机；见 [multi-host.md](../multi-host.md)。

> 补充（N1 规划）：容器/Compose 原始日志继续由 Docker `json-file` 写入 `/var/lib/docker/containers/<id>/<id>-json.log`（默认 `max-size=10m`/`max-file=3`，已有 `daemon.json` 不覆盖），日志中心通过 `docker logs`/`docker compose logs` 按固定容器 ID/Stack 查询，不写入 SQL；详见 [logging.md](logging.md)。

> 补充（v0.1.0）：已实现 Docker 能力探测与受控组件安装 `components.install`（白名单 `docker`，映射 apt/dnf/pacman 发行版包，异步 Job、systemd 启用与 `docker info` 健康校验；首次安装可写入默认日志轮转 `/etc/docker/daemon.json`，已有配置保留；不将 `rspanel` 用户加入 docker 组）。
