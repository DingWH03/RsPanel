# 容器与应用商店模块（containers-apps）

> 实现状态（v0.1.0 未发布）：已实现 Docker 探测与受控安装引导、容器列表/详情/统计/启停重启/删除/exec 终端/日志、镜像列表/拉取 Job/删除/清理、网络与卷 CRUD、Docker daemon.json 受控配置（镜像加速/json-file 日志轮转/live-restore，备份重启失败回滚）、registry 登录/退出（密码经 stdin，不落日志/审计）、共享 `rspanel-proto::container_contract` 校验与完整前端容器页；应用商店独立官方仓库 + 用户自定义 Git 源设计已确认（ADR-0014），RsPanel 侧已实现源种子/CRUD、`app-store.sync` Job（受限 Git、固定 commit、签名/TOFU/unsigned、快照缓存）、目录/详情 API 与源管理/目录页面；Compose Stack 受管目录/校验/apply/up/down/restart/remove/logs 与漂移检测、应用模板变量校验/渲染/secret 加密存储/安装/升级/卸载 Job 与前端闭环已实现（共享 `rspanel-stack` 契约，`schema_migrations` 幂等迁移）；私有源凭据、auto_sync 定时调度与旧快照清理已实现（A4/A5）；剩余真实 Docker 宿主上的端到端验收记录（ISSUE-024）。

## 1. 职责与边界

- **容器管理**：探测/引导安装 Docker 引擎；管理容器（列表/启停/重启/删除/日志/资源统计/exec 终端）、镜像（列表/拉取/删除）、网络、卷；管理 Compose stack（部署、更新、启停、删除）。
- **应用商店**：声明式应用模板（manifest + compose 模板 + 变量 schema + 图标/说明）的索引、校验、渲染、安装/升级/卸载/状态；受管 stack 目录与数据保留策略。应用模板不硬编码在主页，官方仓库独立维护（建议 `DingWH03/rspanel-appstore`），同时作为模板参考实现；管理员可添加自己的 Git 仓库 HTTPS 链接作为应用源。外部仓库内容只当数据校验，不执行脚本；完整仓库格式、信任模型、同步缓存与 API 见 [app-store-repository.md](../app-store-repository.md)。
- **实现**：Agent 侧 `rspanel-container`（受控 `docker`/`docker compose` CLI 参数数组调用、受管目录与校验、daemon.json 受管合并）、`rspanel-terminal` 容器 exec PTY（`docker exec -it <id> sh|bash`）；Server 侧登记（`app_stacks`、`app_stack_variables`）、Job 编排、审计与权限；校验规则统一在纯契约 crate `rspanel-proto`（`container_contract`/`database_contract`），server 只做 API/Job/审计并全部经 Agent UDS RPC 执行宿主操作。
- **主机作用域**：容器/stack/应用实例均属于目标 `host_id`（v0.1 仅 `local`）；唯一约束 `(host_id, name)`；stack 工作目录由 Agent 按自身配置解析并在 `observed_json` 回传，控制面不保存 `work_dir`；所有 API/RPC/审计/事件带 `host_id`。
- **不负责**：Kubernetes、Podman（后续可做适配器）、任意 docker run 自由表单（v0.2 再评估）、远程容器主机（多机阶段 M7/M8 随主机上下文扩展）。

## 2. Docker 引擎管理与能力探测

- 探测项：`docker` CLI、Docker daemon socket（`/var/run/docker.sock`）可访问性、版本、`docker compose` 插件可用性、cgroup v2、存储驱动（信息摘要）。
- 安装引导：`POST /api/v1/hosts/local/components/install`（组件 `docker`）创建 `components.install` Job（通过 `rspanel-pkg` 安装发行版 `docker`/`docker.io`/`moby` 等包名，按发行版适配；启用并启动服务；校验 `docker info`；不覆盖已有 `daemon.json`）。若发行版仓库包名差异导致无法安装，返回明确错误与手动指引，不静默失败。
- 未安装/daemon 未运行：API 返回 `dependency_missing`/`service_unavailable` 并在 UI 展示引导按钮；不影响面板其他模块。
- Docker daemon 配置（已实现，受控）：`containers.daemon_config.get/apply` 读写 `/etc/docker/daemon.json`，仅允许 `registry-mirrors`（仅 https URL、≤10）、`log-driver=json-file` 的 `max-size`/`max-file`（1–100）、`live-restore`；保留其他未知字段但读取只返回受管字段（不暴露 `auths` 等敏感配置）；apply 前备份旧文件到 Agent 私有目录（0700/0600）、临时文件保留原权限并原子 rename、`systemctl restart docker`，失败恢复旧文件并重启后返回 `apply_failed_rolled_back`；API 必须 `confirm=true`，写审计（不含敏感配置）。
- Registry 凭据：`containers.registry_login` 通过 `docker login --username <user> --password-stdin <registry>` 传入密码（不经命令行/结果/日志/审计），`containers.registry_logout` 退出；registry 主机名校验禁止 URL scheme 与空白/控制字符；Server API 需 `containers:manage` + CSRF，响应/审计仅含 registry/username/输出。

## 3. 容器管理设计

### 3.1 容器

- 列表：`containers.list`（`all?: bool`，分页/过滤）返回 id（短）、name、image、state、status、ports、created、labels；不返回 env 敏感值（或仅返回键名）。可通过 Docker labels 识别 RsPanel 管理的 stack（`com.docker.compose.project=rp_<id>`）。
- 操作：`start/stop/restart/kill/pause/unpause`（`containers.action`）与 `containers.remove`（API 强制 `confirm=true`，可选 `force`）；操作前校验容器引用（`valid_container_ref`，禁止前导 `-`/非白名单字符）；冲突/不存在/依赖缺失映射结构化错误；删除写审计。
- 日志：`containers.logs`（`tail` 默认 200、`since`、`timestamps`、`follow` 流式）→ server 经 SSE/WS 转发（v0.1 采用一次性尾部 + 可选 follow 流）；限制单次字节/行数；日志内容仅授权用户可读。
- 资源统计与详情：`containers.stats`（`docker stats --no-stream --format {{json .}}` 一次性采样，返回 CPU/内存/网络/块 IO/PIDs 字符串）；`containers.inspect`（`docker inspect` 后仅返回 id/name/image/created/platform/state/restart_count/labels/mounts，脱敏不返回 Env/命令行等）；前端 `GET /containers/{id}/stats` 与 `GET /containers/{id}` 展示。
- exec 终端：`POST /api/v1/containers/{id}/exec` 校验 `containers:manage` + `terminal:use`、CSRF、会话并发上限与 `host_id=local`，调用 Agent `terminal.open` 携带 `container_id`/`shell`/`cols`/`rows`；Agent 经 `rspanel-terminal::Terminal::spawn_docker_exec` 以白名单参数 `docker exec -it <container_id> sh|bash` 创建 PTY 并复用现有终端 UDS 流帧/WS 桥接/关闭/超时回收；`cwd` 在容器 exec 中拒绝；审计 `containers.exec` 成功/失败记录 host/container/shell/尺寸（不记录输入输出）；前端容器页内嵌 xterm exec 面板。
- v0.1 以 Compose stack 与应用模板为主（更安全可复现）；不提供自由单容器创建表单（单容器创建列入 roadmap v0.2+）。

### 3.2 镜像/网络/卷

- 镜像：列表（id/tags/size/created）；拉取 `POST /api/v1/images/pull` 创建 `containers.image.pull` Job（202 + Location，Agent `containers.pull` 带 900s 超时，结果输出截断脱敏，失败记录 `error_json`）；删除 `DELETE /api/v1/images/{*image}?confirm=true[&force=true]`（Agent `docker rmi`，被容器引用映射 409 `conflict`）；清理 `POST /api/v1/images/prune`（`confirm=true`，Agent `docker image prune -f`）；镜像引用白名单校验（禁止空白/前导 `-`）。
- 网络：`GET/POST /api/v1/networks`、`DELETE /api/v1/networks/{id}?confirm=true`；创建仅允许 `bridge/overlay/macvlan/ipvlan` 驱动与合法资源名；删除内置 `bridge/host/none` 返回 409，使用中冲突 409；列表跳过不可解析行并标记 `builtin`。
- 卷：`GET/POST /api/v1/volumes`、`DELETE /api/v1/volumes/{name}?confirm=true`；删除确认失败 400、使用中 409；不提供卷内容浏览。
- 所有删除/清理/配置应用操作均要求确认字段（缺失返回 400）并写审计；Docker 命令均通过参数数组与白名单校验，禁止 shell 拼接。

## 4. Compose Stack 设计

- 受管目录：由 Agent 按自身配置解析（`[stacks] root`，默认 `/opt/rspanel/stacks/<stack_id>/`，M7+ 按主机配置可不同）：包含 `compose.yaml`（0640，模板渲染或用户导入）、`.env`（secret `${RSPANEL_SECRET_<key>}` 值，单引号字面量 0600，仅存在敏感变量时写入）、`meta.json`（0600，stack 元数据/compose 哈希/模板信息）、`backups/ts-*`（apply 前备份旧文件，0700）。项目名固定 `rp_<stack_id>`。控制面只登记逻辑 ID/状态/`observed_json`，不存 `work_dir` 绝对路径（Agent 响应中的 `work_dir`/`backup_path` 在入库前剥离）。
- 操作接口（`containers.stacks.*` 由 Agent 执行）：
  - `stacks.list/status`：扫描受管根目录，读取 compose 哈希与 `meta.json` 记录哈希判定 `drifted`，通过 `docker compose -p <project> -f <file> ps --format json` 获取容器/健康摘要；不存在的 stack 返回 `exists=false` 且不要求 Docker。
  - `stacks.apply`：先经共享 `rspanel-stack` 校验 Compose，再将旧文件备份到 `backups/`，原子写入 compose/env/meta → `docker compose config --quiet` 校验 → `pull` → `up -d --remove-orphans` → 查询状态返回；任一阶段失败自动恢复旧文件并尽力恢复旧版本运行（返回 `apply_failed_rolled_back`），首次部署失败清理写入文件。
  - `stacks.up/restart/down`：对现有受管文件执行 `up -d --remove-orphans`/`restart`/`down`（`down` 默认不删卷）。
  - `stacks.remove`：`down` 后删除受管文件（保留数据目录与其他文件，空目录移除）；`remove_volumes=true` 时 `down -v` 并删除整个 stack 目录；Server 端删除卷需 `confirm=<stack name>` 二次确认。
  - `stacks.logs`：`docker compose logs --no-color --tail N [service]`，合并 stdout/stderr 并支持关键字过滤与行数截断。
- **校验**（共享 crate `rspanel-stack`，Server 预校验 + Agent apply 二次校验一致）：compose YAML 解析为结构体，顶层仅允许 `services`/`volumes`/`networks`；`services` 非空映射（≤50）；**v0.1 仅允许预构建 `image`，不支持 `build`**；服务键白名单 `image/restart/ports/environment/volumes/command/entrypoint/healthcheck/depends_on/labels/hostname/user/working_dir/tmpfs/read_only/stop_grace_period`，拒绝 `privileged/cap_add/cap_drop/devices/pid/ipc/uts/userns_mode/sysctls/security_opt/cgroup_parent/volumes_from/external_links/links/extends` 等；端口必须为 1–65535 的数字/短映射；卷只允许已声明具名卷或 `./` 相对受管数据目录（拒绝绝对宿主路径、`..`、`docker.sock`）；环境变量键/值类型校验；`healthcheck` 键白名单。变量校验支持 `string/number/boolean/port/select/secret`、required/default/min/max/min_length/max_length/pattern（受限正则子集，无 lookaround/反向引用）/options/generate；模板只允许 `{{ var }}` 并做 YAML 引号上下文转义，secret 渲染为 `${RSPANEL_SECRET_<key>}` 而不内联明文（单引号包裹 secret 被拒绝）。不符合返回 `422 validation_failed`（或 Agent `config_validation_failed`），需高级功能的部署列入 v0.2+。
- **状态与漂移**：`meta.json` 记录 compose 哈希；Agent 读取实际 `compose.yaml` 哈希不一致时返回 `drifted=true`；Server `observed_json` 保存状态摘要（不含 `work_dir`）。`reapply` 使用固定快照与变量重新渲染并 apply，可恢复受管文件。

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
- 渲染：`rspanel-stack::render_template` 固定受限模板引擎（仅 `{{ var }}` 占位符，拒绝 `{% %}`/`{# #}`/未知变量/非法标识符）；扫描 YAML 单引号/双引号/注释上下文做对应转义，未加引号的字符串变量只允许安全字符；secret 渲染为 `${RSPANEL_SECRET_<key>}` 并写入 `.env`（0600，单引号字面量，值禁止换行/控制字符/单引号），输出 compose.yaml 再次经结构校验。
- 变量存储：非敏感值存 `app_stack_variables.value_json`；secret 在入队前用 master key 加密写入 `secrets`（AAD=`app_stack:<stack_id>:<key>`），变量行只存 `secret_id`，Job 参数/日志/审计不包含明文；升级时同 key 复用旧 secret（或用户提供新值后清理旧 secret），失败回滚删除新建 secret。
- 数据目录：模板声明命名卷或受管相对数据目录（如 `./data/...`）；卸载默认保留数据目录/卷，删除需显式确认（`remove_volumes=true&confirm=<stack name>`）。

### 5.2 应用源、签名与同步

- **独立官方仓库**：官方商店仓库（建议 `DingWH03/rspanel-appstore`）包含 `rspanel-store.yaml`、`index.json`、`rspanel-store.sig`、`templates/<app_id>/<version>/`、schema 与校验脚本；同时作为用户 fork 模板。仓库格式、manifest/index 字段、模板占位符语法与签名格式见 [app-store-repository.md](../app-store-repository.md)。
- **多源与 URL**：server 维护 `app_sources`/`app_source_snapshots`/`app_catalog_cache`；默认种子 `official` 源指向官方 Git 仓库并可配置镜像 URL；管理员可添加自定义 Git HTTPS URL + 可选 ref（分支/标签/提交），仅允许 HTTPS，禁用 hooks/submodule/危险 Git 协议。**私有源凭据（A5 已实现）**：创建/更新源时可提供 `auth_username` + `auth_password`（或 token）或 `clear_auth=true`，凭据 JSON 使用 master key 加密写入 `secrets`（AAD=`app_source:<source_id>:auth`，响应只返回 `has_auth`，审计/日志/Job 参数不含凭据）；同步时在临时 0700 目录生成 askpass 脚本，仅通过受限环境（`RSPANEL_GIT_USERNAME/PASSWORD`）传递，`-c credential.helper=` 与 `GIT_TERMINAL_PROMPT=0` 禁止缓存/交互，错误消息脱敏，任务结束/失败均清理临时目录；删除/清除/更新源凭据同步删除旧 secret。
- **自动同步与快照保留（A4 已实现）**：后台调度器默认每 `RSPANEL_APPSTORE_AUTO_SYNC_TICK_SECS=300` 秒扫描 `enabled && auto_sync` 且距上次同步超过 `sync_interval_hours` 的源（首次 `last_sync_at` 为空会触发），创建 `app-store.sync` Job（created_by 为空、参数 `auto=true`，写系统审计 `app_sources.sync`，检查活跃同源任务防重复）。每次 tick 同时清理旧快照：每源保留 `active`/`awaiting_trust`、被 `app_stacks.source_snapshot_id` 引用的快照以及最近 `RSPANEL_APPSTORE_SNAPSHOT_KEEP`（默认 2）个 superseded/其他快照，删除 `app_catalog_cache`/`app_source_snapshots` 行和 `snapshots/<id>` 目录。
- **信任模式**：官方源固定内置 Ed25519 指纹；自定义源 `pinned_key`、`tofu`（首次同步后待管理员确认指纹）或显式 `allow_unsigned`（持续警告）。签名覆盖 `index.json`，索引列出每个模板文件的 SHA-256；同步固定 commit SHA 与哈希，失败保留旧 `active` 快照。
- **同步 Job**：`app-store.sync` 在临时目录拉取/校验/解析全部 manifest 与 Compose 模板安全约束后原子切换快照；套用大小/文件数/超时限制；同步/信任/凭据操作写审计与脱敏日志。
- 安装（API 预校验加密存储 + `app-stack.apply` Job）：锁定已信任的 `active` 快照（`source_id`/`app_id`/`version`/commit/manifest+compose SHA-256）→ 校验 manifest/version/min_rspanel_version/变量（`generate=true` 的 secret 自动生成 24+ 字符 URL-safe 值；缺失必填或 pattern/范围不符返回 422）→ secret 加密存 `secrets`、变量登记先落库 → Job 内校验缓存模板哈希、解密 secret 渲染 Compose（secret 仅 `.env` 0600）→ 调 Agent stack apply（创建目录、写文件、compose config 校验、pull/up）→ 更新 `app_stacks` 状态/compose 哈希/`observed_json`（剥离 `work_dir`）→ 失败标记 `failed` 并保留日志/数据目录供排查（不删除数据）。
- 升级：仅允许同一 `source_id` + `app_id` 更高语义版本（默认取当前 active 源最新版本，可显式指定）；新 manifest 必填变量需用户填写（已有变量/secret 复用）；先更新期望版本/变量并携带旧状态与 secret ID 元数据入 Job；Agent apply 失败自动恢复旧 compose 文件并回滚 DB 栈元数据/变量、清理新建 secret，成功后清理被替换的旧 secret。
- 卸载：`DELETE /api/v1/app-stacks/{id}` 调 `containers.stacks.remove`（默认 `down` + 保留数据卷/目录 + 删除登记/变量/secret 引用与加密行）；`remove_volumes=true` 必须 `confirm=<stack name>`；模板来源写 `apps.uninstall` 审计，自定义来源写 `stacks.remove`。
- **动作扩展**：v0.1 模板仅支持内置安全动作 `restart`（start/stop/up/down 由 stack 生命周期操作覆盖），不支持模板内任意宿主脚本或自定义 lifecycle hook；v0.2+ 通过 WASM 插件/受控 hook 评估扩展。

## 6. Agent RPC 方法与浏览器 API

**Agent RPC（命名空间 `containers.*` 与终端扩展）**：`containers.status`/`containers.list`/`containers.action`/`containers.logs`/`containers.inspect`/`containers.stats`/`containers.remove`/`containers.pull`/`containers.images.remove`/`containers.images.prune`/`containers.networks.list|create|remove`/`containers.volumes.list|create|remove`/`containers.daemon_config.get|apply`/`containers.registry_login|logout`/`containers.stacks.list/status/apply/up/restart/remove/down/logs`；容器 exec 复用 `terminal.open`（额外参数 `container_id`）与 `terminal.close`。所有变更方法（action/pull/remove/images.*/networks.create|remove/volumes.create|remove/daemon_config.apply/registry_login|logout/stacks.apply|up|down|restart|remove/terminal.open|close）记录 mutation operation 供 Job 对账；冲突错误映射 `-32009 conflict`。

**浏览器 API**

| 方法与路径 | 权限 | 说明 |
|------------|------|------|
| `GET /api/v1/containers/status?host_id=` | `containers:read` | 引擎能力/状态（目标主机） |
| `POST /api/v1/containers/engine/install` | `containers:manage` | 安装 Docker 引擎（必填 `host_id`；202 Job） |
| `GET /api/v1/containers?host_id=` / `{id}` | `containers:read` | 容器列表/详情（脱敏 inspect） |
| `POST /api/v1/containers/{id}/actions` | `containers:manage` | start/stop/restart/pause/unpause/kill（拒绝 remove，删除必须走确认接口；同步） |
| `DELETE /api/v1/containers/{id}?confirm=true&force=` | `containers:manage` | 删除容器（必须确认，可选 force；审计） |
| `GET /api/v1/containers/{id}/logs?tail=&since=` | `containers:read` | 日志尾部 |
| `GET /api/v1/containers/{id}/stats` | `containers:read` | 资源统计快照 |
| `POST /api/v1/containers/{id}/exec` | `containers:manage` + `terminal:use` | 创建容器 exec 终端会话（`host_id`/`shell`/`cols`/`rows`；返回 `ws_url`，创建审计） |
| `GET /api/v1/ws/terminal/{session_id}` | `terminal:use` | 复用终端 WS（会话绑定 host_id 与容器 exec） |
| `GET/POST /api/v1/containers/daemon-config` | `containers:read` / `containers:manage` | 读取受管 Docker daemon 配置摘要 / 应用（`confirm=true`，备份+重启+失败回滚） |
| `POST /api/v1/containers/registries/login`、`/logout` | `containers:manage` | registry 登录（密码 stdin，不落日志/审计）/退出 |
| `GET /api/v1/images?host_id=` / `POST /images/pull` | `containers:read` / `containers:manage` | 镜像列表 / 拉取（202 Job，`host_id` + `image`） |
| `DELETE /api/v1/images/{*image}?confirm=true&force=` | `containers:manage` | 删除镜像（必须确认，被引用 409） |
| `POST /api/v1/images/prune` | `containers:manage` | 清理悬空镜像（body `confirm=true`） |
| `GET/POST /api/v1/networks`、`DELETE /api/v1/networks/{id}?confirm=true` | `containers:read` / `containers:manage` | 网络列表/创建/删除（内置保护、冲突 409） |
| `GET/POST /api/v1/volumes`、`DELETE /api/v1/volumes/{name}?confirm=true` | `containers:read` / `containers:manage` | 卷列表/创建/删除（删除确认，使用中 409） |
| `GET /api/v1/app-stacks` / `{id}` | `apps:read` | stack 列表/详情（支持 `?host_id=`；含 `host_id`、来源/快照/模板哈希/状态/健康/`observed`/脱敏变量列表） |
| `POST /api/v1/app-stacks` | `apps:manage` | 自定义 compose 部署（`host_id`/`name`/`compose_yaml`；202 Job；`rspanel-stack` 先校验） |
| `POST /api/v1/app-stacks/{id}/actions` | `apps:manage` | `up/down/restart/reapply`（202 Job；`reapply` 用固定快照/变量重渲染并 apply） |
| `DELETE /api/v1/app-stacks/{id}` | `apps:manage` | 卸载/删除（默认保留数据；`remove_volumes=true&confirm=<name>` 删除卷与目录；同步 Agent 调用） |
| `GET /api/v1/app-stacks/{id}/logs?service=&tail=&q=` | `logs:read` | Compose 栈日志尾部查询（日志中心 Tab + 应用页日志面板） |
| `GET /api/v1/app-store/sources` / `POST` | `apps:read` / `apps:manage` | 应用源列表/添加自定义 Git 仓库源（URL/ref/trust_mode/可选凭据引用） |
| `PATCH/DELETE /api/v1/app-store/sources/{id}` | `apps:manage` | 修改/删除源（缓存清理；凭据不回显） |
| `POST /api/v1/app-store/sources/{id}/sync` | `apps:manage` | 触发 `app-store.sync` Job（202）；固定 commit 快照、校验签名/哈希/模板 |
| `POST /api/v1/app-store/sources/{id}/trust` | `apps:manage` | TOFU 模式确认待信任指纹并激活快照 |
| `GET /api/v1/app-store/catalog` | `apps:read` | 查询已启用/已信任源的目录（支持 source_id/q/category；含来源、签名状态、版本） |
| `GET /api/v1/app-store/catalog/{source_id}/{app_id}` | `apps:read` | 应用详情（版本/manifest 变量/README/哈希与快照信息） |
| `GET /api/v1/app-store/snapshots/{snapshot_id}/apps/{app_id}/{version}/icon` | `apps:read` | 读取校验快照缓存内的白名单应用图标（`icon.svg/png/webp/jpg`，拒绝符号链接/超 512 KiB，`nosniff` + 只允许样式的最小 CSP + 私有缓存 300s；无图标/不存在返回 404） |
| `POST /api/v1/app-store/install` | `apps:manage` | 安装应用（`host_id`、`source_id`、`app_id`、可选 `version`/`name`、`variables`；secret 不入 Job 参数；202 Job） |
| `POST /api/v1/app-store/install/{stack_id}/upgrade` | `apps:manage` | 升级到同一源/应用更高版本（可选 `version`/`variables`；失败回滚旧版本/变量；202 Job） |

> 权限边界固定：底层 Docker 资源使用 `containers:read/manage`；`app-stacks` 与应用商店统一使用 `apps:read/manage`（安装/升级/操作 stack 时由 server 以 `apps:manage` 校验并对 Agent 发起容器编排；不再做“或”组合/双重可选）。应用源同步/信任/安装/升级均写审计；SSE `resources` 事件 `app_source.synced`/`app_stack.status`。

- 事件：`resources: container.status`（低频状态变化/操作完成）；Job 事件用于拉取/部署进度与日志。
- 审计：`containers.action/remove/exec/images.pull/remove/prune/networks.create/remove/volumes.create/remove/daemon_config.apply/registry_login/registry_logout/stacks.apply/down/restart/remove`、`apps.install/upgrade/uninstall`（均记录 `host_id`，不记录变量明文/secret/registry 密码）。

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
- [x] Compose stack 部署、更新、停止、删除与失败回滚测试；模板变量校验与 YAML 注入测试（`rspanel-stack` 单测、`rspanel-container` 单测、`stacks_it` 集成测试覆盖安装/升级回滚/动作/日志/自定义栈/卸载/审计）。
- [x] 独立官方商店仓库提供 3 个示例模板（Nginx 静态/Redis/PostgreSQL）；官方源与用户自定义 Git 仓库源同步/签名信任/目录详情验证；生产包安装后官方源同步冒烟通过；安装/升级/卸载以假 Agent 集成测试验证（真实 Docker 宿主机部署与失败回滚待 ISSUE-024 端到端矩阵补充记录）。
- [x] 权限/审计/敏感挂载与 privileged 拒绝测试、secret 不泄漏到 Job/Compose/页面的断言通过；持久化数据默认保留行为验证通过。

## 10. 后续规划

- 应用仓库格式/多源同步/签名信任已纳入 ISSUE-045（N3-4）；模板升级迁移动作（受限/WASM/受控 hook）、自定义单容器创建、镜像仓库凭据管理、registry mirror 管理、Compose 项目日志流式/SSE、Podman 适配、应用备份集成列入后续 roadmap v0.2+。
- 多机：容器/stack 操作按 `host_id` 路由到目标主机 Agent（M7+ 经 Gateway 流），单主机离线返回 `503 host_offline` 且不影响其他主机；见 [multi-host.md](../multi-host.md)。

> 补充（N1 规划）：容器/Compose 原始日志继续由 Docker `json-file` 写入 `/var/lib/docker/containers/<id>/<id>-json.log`（默认 `max-size=10m`/`max-file=3`，已有 `daemon.json` 不覆盖），日志中心通过 `docker logs`/`docker compose logs` 按固定容器 ID/Stack 查询，不写入 SQL；详见 [logging.md](logging.md)。

> 补充（v0.1.0）：已实现 Docker 能力探测与受控组件安装 `components.install`（白名单 `docker`，映射 apt/dnf/pacman 发行版包，异步 Job、systemd 启用与 `docker info` 健康校验；首次安装可写入默认日志轮转 `/etc/docker/daemon.json`，已有配置保留；不将 `rspanel` 用户加入 docker 组）。
