# 应用商店仓库与应用源设计（App Store Repository & Sources）

> 状态：设计已确认（ADR-0014 Accepted）；官方仓库与签名密钥仓库已创建，应用商店同步/安装代码按 roadmap 的 ISSUE-045 / ISSUE-013 实现。本文定义 RsPanel 应用商店的外部仓库格式、官方仓库与用户自定义仓库源、签名信任、同步缓存、安装流程与安全边界；实现按 [roadmap.md](roadmap.md) 的 ISSUE-045 / ISSUE-013 分阶段推进。

## 1. 目标与边界

- **官方商店独立成仓**：应用模板不硬编码在 RsPanel 主仓库；官方仓库 `https://github.com/DingWH03/rspanel-appstore`（分支 `main`，已创建）同时作为模板示例与官方应用商店，遵循同一套开放格式；签名私钥存于独立私有仓库 `DingWH03/keys` 的 `rspanel-appstore/` 目录（可集中存放其他用途密钥，仅维护者访问，不入公开仓库）。
- **用户可自带应用商店**：管理员可在面板中添加任意符合格式的 Git 仓库 HTTPS 链接（可指定分支/标签/提交）作为额外应用源；例如 fork 官方仓库后修改为自己的模板库，或企业内部私有仓库。
- **仓库只承载声明式数据**：`manifest.yaml`、`compose.yaml.tmpl`、说明/图标、生成的索引与签名；不执行仓库中的任何脚本、hook、二进制或模板代码。保留现有 ADR-0007 的「应用 = 受管 Compose Stack + 受控变量/安全校验」边界。
- **可复现与可离线**：每次同步解析到不可变快照（commit SHA + 文件 SHA-256 + 签名状态），安装/升级固定引用已缓存快照；同步失败保留上一有效快照，不破坏已有安装。
- **默认安全**：官方源使用发布内置的 Ed25519 公钥指纹校验索引签名；自定义源默认 TOFU 并在管理员确认指纹后启用；未签名源必须显式开启且持续显示警告。

非目标（v1 设计不包含）：任意脚本/hook 生命周期、模板内访问网络/宿主文件、Dockerfile/build 上下文、从任意 URL 直连安装单个模板、无签名信任的自动执行。

## 2. 仓库格式（`rspanel-appstore` 规范 v1）

### 2.1 目录结构

```text
rspanel-appstore/                     # 官方仓库；用户可 fork 或新建同格式仓库
├── README.md                         # 使用/贡献/fork 为自己的商店说明
├── LICENSE
├── rspanel-store.yaml                # 仓库元数据、store_id、签名信息、目录与限制声明
├── index.json                        # 由脚本生成的应用/版本索引（含哈希与路径）
├── rspanel-store.sig                 # 对 index.json 的 Ed25519 分离签名（可选但官方必须）
├── schema/
│   ├── store.schema.json             # rspanel-store.yaml 结构
│   ├── index.schema.json             # index.json 结构
│   └── manifest.schema.json          # 模板 manifest.yaml 结构
├── templates/
│   └── <app_id>/<version>/
│       ├── manifest.yaml             # 模板声明与变量 schema
│       ├── compose.yaml.tmpl         # 受限占位符的 Compose 模板
│       ├── README.md                 # 可选说明（Markdown，前端净化渲染）
│       ├── icon.svg                  # 可选图标（PNG/WebP/SVG，SVG 需净化）
│       └── changelog.md              # 可选版本变更说明
├── scripts/
│   ├── validate.py                   # 校验仓库/模板/索引；CI 与本地使用（Python3 + PyYAML）
│   └── build-index.py                # 确定性生成 index.json；--sign 可选调用签名工具
└── .github/workflows/validate.yml    # PR/push 校验：构建索引、禁止篡改已发布版本
```

- 仓库中允许出现 `docs/`、`LICENSE`、CI 配置等非模板文件，但同步器只读取/校验 `rspanel-store.yaml`、`index.json`、`rspanel-store.sig` 与 `templates/<app_id>/<version>/` 下被索引列出的文件；其他目录不会被安装或执行。
- 禁止符号链接、submodule、可执行位脚本作为模板文件；同步器拒绝路径穿越、绝对路径、重复路径、超限文件。
- 建议仓库开启分支保护与 PR 校验；已发布的 `<app_id>/<version>` 目录不可修改（修复/更新必须发布新版本）。官方仓库通过 CI 检查 base 分支中已存在的版本目录哈希未被修改。

### 2.2 仓库元数据 `rspanel-store.yaml`

```yaml
schema_version: 1
store_id: official                 # [a-z0-9][a-z0-9_-]{1,48}，同一源可更改名称但建议稳定
name: RsPanel Official App Store
description: Declarative Compose app templates maintained by RsPanel.
maintainer: RsPanel
homepage: https://github.com/DingWH03/rspanel-appstore
index: index.json
signature: rspanel-store.sig
signing:
  algorithm: ed25519
  key_id: official-2026
  # 仅作展示/运维信息，客户端信任必须来自内置/管理员固定的指纹，不能信任仓库内公钥本身
  public_key: "base64:..."
categories:
  - web
  - database
  - cache
  - tools
limits:
  max_apps: 500
  max_versions_per_app: 100
  max_file_bytes: 524288
  max_template_bytes: 5242880
```

- `store_id` 用于展示与审计；真正身份由源 URL + 固定提交/签名指纹共同确定。
- `categories` 是已知分类白名单的超集；模板 manifest 中未知分类在校验时拒绝。
- `limits` 只能收紧客户端硬上限，不能放宽。

### 2.3 索引 `index.json`

`scripts/build-index.py` 扫描 `templates/` 确定性生成（按 `app_id`、版本语义顺序排序，JSON 紧凑/排序键稳定）：

```json
{
  "schema_version": 1,
  "store_id": "official",
  "generated_at": "2026-12-30T10:00:00Z",
  "apps": [
    {
      "id": "nginx-static",
      "name": "Nginx Static Site",
      "summary": "Serve a static site with Nginx",
      "categories": ["web"],
      "latest_version": "1.0.0",
      "versions": [
        {
          "version": "1.0.0",
          "published_at": "2026-12-30T10:00:00Z",
          "min_rspanel_version": "0.1.0",
          "manifest": "templates/nginx-static/1.0.0/manifest.yaml",
          "compose_template": "templates/nginx-static/1.0.0/compose.yaml.tmpl",
          "readme": "templates/nginx-static/1.0.0/README.md",
          "icon": "templates/nginx-static/1.0.0/icon.svg",
          "files": {
            "manifest.yaml": "sha256:...",
            "compose.yaml.tmpl": "sha256:...",
            "README.md": "sha256:...",
            "icon.svg": "sha256:..."
          },
          "manifest_sha256": "sha256:...",
          "compose_sha256": "sha256:...",
          "deprecated": false
        }
      ]
    }
  ]
}
```

- `files` 必须覆盖该版本目录中全部被允许文件（`manifest.yaml`、`compose.yaml.tmpl`、可选 `README.md`/`changelog.md`/`icon.*`），客户端逐个校验 SHA-256。
- `deprecated` 可由新索引把旧版本标记弃用（原因写 `deprecation_reason`），不删除旧版本行，保证旧快照/安装可追溯。
- `latest_version` 必须存在于 `versions`，且客户端按语义版本选择且满足 `min_rspanel_version`。

### 2.4 分离签名 `rspanel-store.sig`

```json
{
  "schema_version": 1,
  "algorithm": "ed25519",
  "key_id": "official-2026",
  "fingerprint": "sha256:<hex of DER SubjectPublicKeyInfo>",
  "index_sha256": "sha256:<hex>",
  "signature": "<base64 Ed25519 signature over exact index.json bytes>"
}
```

- 签名针对 `index.json` 原始字节，验证时先比对 `index_sha256` 与指纹，再用固定公钥验签；索引内所有模板文件再由 SHA-256 传递信任。
- `rspanel-store.yaml` 的 `signing` 记录 `algorithm`、`key_id`、`public_key`（base64 DER SPKI）与 `fingerprint`；仓库内公钥仅作展示，客户端信任来自内置/管理员固定的指纹。
- 官方私钥存于私有仓库（当前为 `DingWH03/keys`，含签名脚本与密钥元数据），绝不放公开仓库或主程序源码；官方发布通过该仓库签名脚本生成 `rspanel-store.sig`。
- RsPanel 发布内置官方公钥指纹列表（支持双指纹轮换）；官方当前 key：`key_id=official-2026`、`fingerprint=sha256:692a1a739107fd67e15a23de3a5d978fe64e00af27ddca58ee53288f418c2c8b`。管理员可禁用官方源但在 UI 中不能静默替换其固定指纹。

### 2.5 模板 `manifest.yaml`

```yaml
schema_version: 1
id: redis
name: Redis
version: 1.0.0
summary: In-memory data store
description: Lightweight Redis cache service managed by RsPanel.
categories: [cache]
maintainer: RsPanel
license: BSD-3-Clause
min_rspanel_version: "0.1.0"
icon: icon.svg
readme: README.md
changelog: changelog.md
variables:
  - key: port
    label: Host Port
    description: Host port mapped to Redis 6379
    type: port
    default: 6379
    required: true
  - key: password
    label: Redis Password
    type: secret
    required: false
    generate: true
    min_length: 16
  - key: maxmemory
    label: Max Memory
    type: string
    default: "256mb"
    pattern: "^[0-9]+(mb|gb)$"
compose:
  template: compose.yaml.tmpl
  primary_service: redis
healthcheck:
  type: container_state
  service: redis
  timeout_secs: 60
links:
  - title: Documentation
    url: https://redis.io/docs/
```

- 变量类型：`string`、`number`（可带 `min`/`max`）、`boolean`、`port`（1..65535）、`select`（`options` 非空）、`secret`（`required`/`min_length`/`max_length`/`pattern`/`generate`，禁止固定 `default`）。
- `key` 为 `[a-z][a-z0-9_]{1,40}` 唯一；`compose.primary_service` 必须存在于渲染后的 Compose 服务中。
- `min_rspanel_version` 必填；`max_rspanel_version` 可选；版本号遵循 SemVer，同 `app_id` 版本不可复用。
- manifest 使用严格字段白名单（未知字段报错）；`description`/README 仅作为文本展示，禁止 HTML 脚本；`links` 仅限 `https://` URL。

### 2.6 Compose 模板与占位符

`compose.yaml.tmpl` 仅支持 `{{ variable_key }}` 占位符（无循环、无表达式、无函数、无任意代码）：

```yaml
services:
  redis:
    image: redis:7.2-alpine
    restart: unless-stopped
    ports:
      - "{{ port }}:6379"
    environment:
      REDIS_PASSWORD: "{{ password }}"
    volumes:
      - "data:/data"
volumes:
  data: {}
```

渲染规则：

- 非 secret 变量按 YAML 安全标量转义后替换；不同位置的类型必须符合 schema（如 `port` 为数字）。
- secret 变量不允许明文进入渲染后的 `compose.yaml`：渲染器替换为 `${RS_<KEY>:?RS_<KEY> is required}` 形式的 Compose 环境引用，并在 Agent 生成的 `.env`（0600）中写入实际值；secret 占位符仅允许出现在 `environment`/`env_file` 值上下文（由校验器静态检查）。
- 渲染后再次经结构化 Compose 校验与安全策略：拒绝 `build`、`privileged`、`cap_add`/`cap_drop` 外的高危能力、`devices`、`network_mode: host`、`pid: host`、`ipc: host`、危险宿主挂载（`/var/run/docker.sock`、`/`、`/etc`、`/proc`、`/sys` 等）、外部 `env_file`、未知/危险 YAML 锚点别名炸弹；仅允许受管数据目录占位符或具名卷。
- 镜像必须为固定仓库/标签或 digest（禁止 `build`）；默认非特权运行，若模板需要 root 容器需 manifest 显式声明并仍有 compose 策略审核（v1 默认拒绝 `user: root`? 保持与现有安全约束一致，至少拒绝 privileged 与危险挂载）。
- 模板渲染仅由受控代码完成（计划新共享 crate `rspanel-appstore`，server 用于同步校验/预检、Agent 用于最终渲染与校验），不执行模板脚本。

## 3. 应用源、信任与同步

### 3.1 源类型与 URL

| 类型 | 来源 | 说明 |
|------|------|------|
| `official` | RsPanel 发布配置内置的官方仓库 URL/分支与固定公钥指纹 | 默认种子源；可禁用但不可在 UI 中篡改固定指纹；URL 可由服务端配置覆盖以支持镜像/自托管官方镜像 |
| `custom` | 管理员添加的 Git 仓库 HTTPS URL（可带 `ref`：分支/标签/提交） | 支持 GitHub/GitLab/Gitea/Gitee 或自建 Git HTTPS；仅支持 HTTPS（开发/测试可显式 `allow_http_loopback`）；不支持 SSH/`git://`/`file://`/`ext::` |

- 创建自定义源时可指定 `trust_mode`：
  - `pinned_key`：填写/粘贴 Ed25519 公钥指纹；每次同步必须验签通过。
  - `tofu`（默认）：首次同步验证签名后把指纹保存为 `pending_fingerprint`，快照状态 `awaiting_trust`（不可见/不可安装）；管理员在 UI 核对指纹并点击信任后固定指纹并激活。
  - `allow_unsigned`：不要求签名但强制校验 `index.json` 内所有文件 SHA-256，且 UI/审计持续标记 `unsigned` 警告。
- 私有仓库可选 `auth_secret_id` 引用 `secrets` 表（HTTPS Token/Basic），API 只返回 `has_auth: true`，同步时通过内存/临时 askpass 传给 git，绝不写入日志、命令参数或数据库明文。
- 校验 URL 禁止重定向到内网/链路本地/元数据地址（默认 `allow_private_remotes=false`；自建内网 Git 需管理员显式开启）；解析 DNS 后全部地址检查，超时/大小限制与错误脱敏。

### 3.2 同步流程（`app-store.sync` Job）

1. Server 后台/管理员触发 `POST /api/v1/app-store/sources/{id}/sync`（202 Job `app-store.sync`；审计 `app_sources.sync`）。
2. 在临时目录执行受限 Git 拉取：`GIT_CONFIG_NOSYSTEM=1`、`GIT_CONFIG_GLOBAL=/dev/null`、`-c core.hooksPath=/dev/null`、`--no-recurse-submodules`、`--depth 1 --single-branch --no-tags`；解析 ref 到完整 commit SHA；禁止 submodule/symlink；超时（默认 120s）与仓库快照大小上限（默认 50 MiB）。
3. 读取 `rspanel-store.yaml`、`index.json`、`rspanel-store.sig`（如配置要求签名）：限制大小、严格 schema；先验证 `index_sha256` 与签名/信任模式，再校验索引中每个路径安全、文件存在且 SHA-256 匹配、无未索引的模板文件；解析全部 `manifest.yaml` 并校验模板存在与 Compose 模板安全性。
4. 通过后写入不可变快照目录 `.../appstore/snapshots/<snapshot_id>/`（`rspanel` 用户所有，0700），数据库事务内把旧 `active` 快照置 `superseded`、新快照置 `active` 并写入 `app_catalog_cache` 行；失败时保留旧 `active` 快照，仅更新 `last_error` 与 Job 失败详情（脱敏，不记录 token）。
5. 同步成功后发布 SSE `resources` 事件 `app_source.synced`；旧快照至少保留最近 2 个及被运行中安装引用者，超过保留/时间窗口后清理缓存目录与 DB 行。

### 3.3 信任状态

- 每个快照记录 `signature_status`: `verified` / `awaiting_trust` / `unsigned` / `invalid`；`verified` 还需匹配固定指纹。
- 首次信任接口 `POST /api/v1/app-store/sources/{id}/trust` body `{fingerprint}` 仅在 `tofu` 且与待确认指纹一致时生效，写审计 `app_sources.trust`；指纹变化直接拒绝并保留旧快照，需管理员显式重新配置源。
- 官方公钥轮换：发布配置携带两个受信指纹，官方仓库签名 `key_id` 对应任一受信公钥即通过，旧密钥在新版本发布后移除。

## 4. 数据模型

### 4.1 `app_sources`

`id`、`name`、`kind`（`official`/`custom`）、`url`、`git_ref` NULL、`trust_mode`（`pinned_key`/`tofu`/`allow_unsigned`）、`pinned_fingerprint` NULL、`pending_fingerprint` NULL、`auth_secret_id` NULL、`enabled`、`auto_sync`、`sync_interval_hours`、`last_sync_at` NULL、`last_commit` NULL、`last_index_sha256` NULL、`last_error` NULL、`created_by` NULL、`created_at`、`updated_at`、`version`。唯一 `uq_app_sources_kind_url_ref(kind, url, git_ref)`（避免重复添加同仓库同 ref）。

### 4.2 `app_source_snapshots`

`id`、`source_id`（FK CASCADE）、`commit_sha`、`index_sha256`、`store_meta_json`、`signature_status`、`trusted_fingerprint` NULL、`status`（`active`/`superseded`/`awaiting_trust`/`failed`）、`error` NULL、`fetched_at`、`activated_at` NULL。索引 `(source_id, status)`；同一源最多一个 `active` 快照（事务内切换）。

### 4.3 `app_catalog_cache`

`snapshot_id`（PK 之一）、`source_id`、`app_id`、`version`、`name`、`summary` NULL、`categories_json`、`icon_path` NULL、`manifest_json`、`manifest_sha256`、`compose_sha256`、`min_rspanel_version`、`deprecated`、`signature_status`、`synced_at`；主键 `(snapshot_id, app_id, version)`；索引 `(source_id, app_id)`。查询目录时 JOIN 当前 `active` 快照；不跨快照混用模板文件。

### 4.4 `app_stacks` 扩展登记

在现有字段上记录安装来源：`source_id` NULL、`source_snapshot_id` NULL、`app_template_id`、`app_template_version`、`template_manifest_sha256`、`template_compose_sha256`、`source_commit` NULL；兼容既有 `source`（`template`/`custom`）。升级必须固定到同一 `source_id` + `app_id` 的更高版本快照；跨源替换需后续显式迁移流程。

模板文件缓存目录位于 server 自有数据目录（`/var/lib/rspanel/server/appstore/snapshots/<snapshot_id>/`，服务运行用户 `rspanel` 所有 0700），控制面不保存宿主受管 stack 目录。

## 5. 浏览器 API、Job 与前端

| 方法与路径 | 权限 | 说明 |
|------------|------|------|
| `GET /api/v1/app-store/sources` | `apps:read` | 列出源：名称/类型/URL/ref/信任模式/固定指纹/启用/最近同步错误/当前快照 commit 与状态；不返回凭据 |
| `POST /api/v1/app-store/sources` | `apps:manage` | 添加自定义 Git 源（URL/ref/trust_mode/pinned_fingerprint?/auth_username?+auth_password?/auto_sync?/sync_interval_hours?）；凭据加密写入 `secrets`，响应只回 `has_auth`；审计 `app_sources.create` |
| `PATCH /api/v1/app-store/sources/{id}` | `apps:manage` | 修改名称/ref/信任模式/启用/自动同步/凭据引用；修改 URL 或信任降级需清空旧验证状态并重新同步；审计 |
| `DELETE /api/v1/app-store/sources/{id}` | `apps:manage` | 删除自定义源及其缓存快照；已有安装实例保留元数据快照引用/只读记录；审计 |
| `POST /api/v1/app-store/sources/{id}/sync` | `apps:manage` | 202 Job `app-store.sync`；Job 日志显示拉取/校验/失败原因 |
| `POST /api/v1/app-store/sources/{id}/trust` | `apps:manage` | TOFU 确认待信任指纹并激活快照；审计 `app_sources.trust` |
| `GET /api/v1/app-store/catalog` | `apps:read` | 查询已信任/已启用源的应用目录，支持 `source_id`、`q`、`category`；返回来源、版本、下载/信任状态、弃用标记 |
| `GET /api/v1/app-store/catalog/{source_id}/{app_id}` | `apps:read` | 应用详情：版本列表、manifest 变量 schema、README、链接、哈希/来源快照 |
| `POST /api/v1/app-store/install` | `apps:manage` | 安装：`host_id`、`source_id`、`app_id`、可选 `version`/`name`/`variables`；202 Job `app-stack.apply` |
| `POST /api/v1/app-store/install/{stack_id}/upgrade` | `apps:manage` | 升级到同一源/应用更高版本（可选 `version`/`variables`）；失败回滚旧版本/变量；202 Job |
| `GET /api/v1/app-stacks` / `{id}` / `{id}/logs` | `apps:read` / `logs:read` | Stack 列表/详情/日志；`POST /app-stacks` 自定义 Compose 部署 |
| `POST /api/v1/app-stacks/{id}/actions` / `DELETE /api/v1/app-stacks/{id}` | `apps:manage` | Stack 生命周期（up/down/restart/reapply/remove）与数据保留确认 |

- `GET /api/v1/app-store/catalog` 响应包含来源字段；`app-store.sync` 与 `app-stack.apply`/`app-stack.action` Job 使用既有 `job` 主题，SSE `resources` 事件 `app_source.synced`/`app_stack.status`。
- 安装/升级/卸载的敏感变量不以明文写入 Job params/日志：API 阶段即加密写入 `secrets`（AAD=`app_stack:<stack_id>:<key>`），`app_stack_variables` 只保存 `secret_id`；Job 只携带 `stack_id`/动作/回滚元数据（旧变量与 secret ID），执行时临时解密并在调用 Agent 时传内存 `env`；Agent 写 `.env` 0600 并使用 `docker compose --env-file`，Job/审计/页面不回显明文。
- 前端应用商店页：源列表与添加/启停/删除、同步 Job 进度提示、TOFU 指纹确认、源签名徽标、目录搜索、应用详情版本/README/manifest、变量表单（按 manifest schema 渲染类型/默认值/select/boolean/secret）、安装/升级表单；受管 Stack 列表/状态/操作/日志/卸载与日志中心 Compose 栈 Tab。

## 6. 安装与生命周期

1. 解析并锁定 `active` 快照（必须 `verified`、或管理员信任后的 TOFU；`allow_unsigned` 源在目录/详情显示 `unsigned` 徽标并审计）。
2. API 预校验 manifest、`min_rspanel_version`、变量值（类型/范围/长度/受限正则/必填/select options）、Compose 安全策略（共享 `rspanel-stack`）；`generate=true` 的 secret 自动生成，secret 加密写入 `secrets`，先登记 `app_stacks`(status=installing)/`app_stack_variables`，Job 参数仅含 `stack_id`/`action`。
3. Job 执行：读取固定快照 `app_catalog_cache` 条目并校验缓存模板文件 SHA-256 与 manifest/compose 哈希；解密该 stack 变量后由 Server 用 `rspanel-stack` 渲染 Compose（secret 渲染为 `${RSPANEL_SECRET_<key>}`，值仅在内存 `env` 中），调用 Agent `containers.stacks.apply`；Agent 二次校验 Compose、备份旧文件、原子写 `compose.yaml`/`.env` 0600/`meta.json`，执行 `docker compose config --quiet`、`pull`、`up -d --remove-orphans`、状态查询；失败 Agent 恢复旧文件并标识 `apply_failed_rolled_back`，首次失败清理写入文件。
4. 成功后更新 `app_stacks` 状态/`compose_hash`/`health_status`/`observed_json`（剥离 `work_dir`），审计 `apps.install`，SSE `resources: app_stack.status`。
5. 升级：要求目标版本同一 `app_id`/`source_id` 且 SemVer 更高（默认当前 active 源最新版本，可显式指定）、已有变量/secret 复用、新增必填变量需用户输入；更新期望版本/变量/快照哈希并把旧栈元数据/旧变量/新建 secret ID 放入 Job 回滚元数据；Agent apply 失败自动恢复旧 Compose 并 DB 回滚旧版本/变量、删除新建 secret，成功清理被替换旧 secret，不删除数据卷。卸载默认 `down` + 保留卷/数据 + 删除登记，删除卷需 `confirm=<stack name>`。

## 7. 安全威胁与控制摘要

| 威胁 | 控制 |
|------|------|
| 恶意仓库脚本/hook | 模板仅数据；git 禁用 hooks/系统配置/submodule/非 HTTPS 协议；不执行仓库内容；manifest 禁止脚本/hook 字段 |
| 仓库内容路径穿越/符号链接/超大文件/zip 炸弹式索引 | 严格相对路径白名单、拒绝 symlink/submodule、文件数/大小/总大小/仓库快照上限；同步前校验全部条目 |
| 模板/Compose 逃逸或 YAML 注入 | 仅 `{{ var }}` 占位符；YAML 安全转义；渲染后再结构化解析并按 Compose 安全策略校验；拒绝特权/宿主挂载/build/危险网络 |
| Secret 泄露 | secret 默认生成/密码框；仅以 `.env` 0600 注入；临时变量在内存中使用；Job params/日志/API 不保存或回显明文；审计脱敏 |
| 签名伪造/中间人/源被篡改 | 官方固定指纹 + Ed25519 验签；自定义源 pinned_key/TOFU 确认；索引与文件 SHA-256 逐级校验；commit 锁定快照；Git HTTPS + SSRF/私网限制 |
| 源仓库被替换/分支漂移 | 已同步快照不可变且安装固定 snapshot/commit；ref 变化在下次同步才生成新快照；失败保留旧快照 |
| 同步耗尽资源 | 超时、大小/文件数限制、Job 取消、临时目录清理、并发限制；失败仅报脱敏错误 |
| README/图标 XSS | 前端纯文本/净化 Markdown，禁止 raw HTML；SVG 图标 sanitize 或禁止；CSP `default-src 'self'`，图标仅同源/CSP 限制 |

## 8. 官方仓库与贡献流程

- 官方仓库建议名：`DingWH03/rspanel-appstore`；默认分支 `main` 作为稳定商店，PR 合入前 CI 运行 `scripts/validate.py`、重建 `index.json` 并校验已发布版本不可变；发布/合并后使用受保护签名流程更新 `rspanel-store.sig`。
- 贡献流程：新增应用或版本 → 更新 manifest/template/README → 本地运行 `python3 scripts/build-index.py --check` → PR CI 校验 → 维护者审核 Compose 安全、资源要求与许可证 → 合并并签名发布。
- 用户创建自己的商店：Fork / 使用本仓库为模板（Use this template）→ 修改 `rspanel-store.yaml` 的 `store_id`/`name` 与 templates → 删除官方签名（配置自己的签名或选择未签名模式）→ 在 RsPanel「应用商店 → 应用源」添加仓库 HTTPS URL；如需签名，使用 `rspanel-ctl appstore keygen/sign/verify`（随 ISSUE-045 提供）或兼容 Ed25519 工具生成 `rspanel-store.sig`。

## 9. 实现拆分（ISSUE-045 / ISSUE-013）

1. **仓库与格式先行（独立 `rspanel-appstore` 仓库）**：schema、`scripts/validate.py`、`scripts/build-index.py`、示例模板（nginx-static/redis/postgres）、CI、README/LICENSE、`rspanel-store.yaml`/`index.json`；官方签名密钥独立私有仓库 `DingWH03/keys/rspanel-appstore`。✅ 已落地。
2. **共享核心 crate**：已新增 `rspanel-stack`（manifest 变量 schema/校验、受限模板渲染、Compose 安全校验，供 Server 预校验与 Agent 复用）；剩余将同步侧 `appstore.rs` 与 `scripts/storelib.py` 进一步收敛到共享规范/夹具（A2）。
3. **Server 侧**：迁移 `app_sources`/`app_source_snapshots`/`app_catalog_cache`、官方源种子与配置、Git 同步 Job、缓存目录、源/目录 API 与审计/SSE、前端应用商店源管理与目录页。✅ 已落地；私有源凭据/auto_sync 调度/快照清理已实现（A4/A5）。
4. **Agent/Compose 安装闭环**（ISSUE-013）：Compose Stack apply/up/restart/down/remove/logs、模板渲染/校验、敏感变量加密与 `.env` 注入、安装/升级/回滚/卸载 Job、前端安装/升级/栈管理页面、Compose 日志接入日志中心。✅ 已落地并有 UT/IT；真实 Docker 宿主端到端验收归入 ISSUE-024。
5. **官方商店发布与文档**：签名索引、版本兼容策略、中英文文档说明（添加自定义源与信任指纹流程）。

## 10. 验收要点

- [x] 仓库格式校验：非法 YAML/未知字段/路径穿越/符号链接/submodule/超限文件/签名失效/文件哈希不符均拒绝且不激活快照；索引/模板确定性重建（外部仓库 `validate.py` 与同步集成测试）。
- [x] 同步：官方源 HTTPS 同步成功（本机安装包冒烟）、自定义本地 Git 源同步成功；TOFU 无签名失败记录错误且不丢失源、allow_unsigned 目录可见、签名源 verified；失败保留旧快照；Job 日志不泄露凭据。待补：真实 HTTPS 自定义源/TOFU 确认成功/固定指纹变更失败与 SSRF/重定向测试（A3）。
- [x] 安装：从自定义源安装（含 secret 自动生成）、变量校验失败 422、Compose 安全拒绝、升级（新必填变量校验/失败回滚旧版本并保留旧 secret/成功升级）、动作/重放/日志/卸载保留数据与审计；来源/快照/哈希可追溯。
- [x] 安全：模板注入/YAML 注入/secret 不进入 Compose 明文或 Job 参数/日志/API 断言通过；权限复用 `apps:manage`/`apps:read`。待补：真实远程仓库 SSRF/重定向对抗测试（A3）。
