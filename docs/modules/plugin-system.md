# 插件系统模块（plugin-system）

> 实现状态（v0.1.0 未发布）：**ISSUE-020 WASM 插件宿主 MVP 已落地（review）**：`wasmtime 52` Component Model 运行时（fuel + epoch 超时、StoreLimits 内存上限、最小默认拒绝的 WASI 上下文）、`rspanel:plugin@1.0.0` WIT 与 host imports（KV/日志/HTTP/notify/capability 代理）、zstd+tar `.rspanel-plugin` 打包/解包/路径与限额安全校验、Ed25519 签名策略、安装/检视/升级/启停/重载/权限/卸载/RPC/UI ticket 与静态 iframe 托管、KV/权限/状态 SQL 仓储、前端插件管理与沙箱 iframe postMessage 桥、`rspanel-ctl plugin pack/verify/keygen` 与 `examples/plugins/hello` 示例插件（KV/notify/host.metrics.read/UI）。剩余：插件仓库/市场、插件 SDK/完整 CLI、独立进程宿主、更多 ABI（事件订阅/定时任务）→ v0.2+；真实发行版 E2E 归入 ISSUE-024。

## 1. 职责与边界

- 在 `rspanel-server`（非特权进程）内提供 **WASM Component Model** 插件运行时（`wasmtime`），管理插件包生命周期：上传安装、manifest 校验、签名/哈希校验、权限（含主机范围）声明与管理员授权、启用/禁用/升级/卸载、KV 存储、调用与资源限额。
- 提供受控 host ABI（WIT）：KV、日志、出站 HTTP、通知、受白名单约束的 Agent 能力代理调用；提供插件 UI 扩展的静态资源服务与沙箱 iframe 桥。
- **不负责**：插件市场/社区评审（v0.2+）、在 Agent（root）进程中运行插件、允许插件直接访问宿主文件/网络/socket、任意脚本执行。插件不进入 Agent；需要宿主能力时经 server 能力代理并受权限与审计约束。

## 2. 插件包与 Manifest

### 2.1 包格式

- 文件扩展名 `.rspanel-plugin`（tar + zstd 压缩，内部结构）：

```text
manifest.yaml          # 必填：元数据、ABI 版本、权限、资源声明
plugin.wasm            # 必填：WASM Component（wasm32-wasip2 兼容组件模型）
ui/                    # 可选：静态 UI 资源（HTML/CSS/JS/图片，构建产物）
assets/                # 可选：图标等静态资源
signature.ed25519      # 可选：对包内容的签名（hex/base64）
```

- 安装解压限制（已实现 `rspanel-plugin::package::PackageLimits`）：总包/解压大小（≤ 32 MiB）、条目数（≤ 1000）、单文件 ≤ 16 MiB、仅普通文件（拒绝目录/链接/设备）、路径安全（拒绝绝对路径、`.`/`..`、反斜杠、控制字符与未知顶级目录；仅允许 `manifest.yaml`、`plugin.wasm`、`signature.ed25519`、`ui/**`、`assets/**`）；解压到受管目录 `[plugin] root`（默认 `/var/lib/rspanel/plugins/<id>/<version>/`，由打包脚本/tmpfiles 创建 `0750 rspanel:rspanel`，插件目录 0700、文件 0600）。
- 内容哈希与签名：`package_hash = sha256(canonical entries)`，按路径排序后对每个非签名条目计算 `len(path)||path||len(data)||data` 的 SHA-256；`signature.ed25519` 对原始 32 字节摘要做 Ed25519 签名（raw 64 bytes / hex / base64）。`plugin.wasm` 必须为 Component 二进制魔数。信任根配置 `[plugin] trusted_signing_keys=[路径]`（支持 raw/hex/base64/SPKI PEM）。**唯一签名策略**：`trusted_signing_keys` 为空时 `signature_status=unsigned`，安装/升级必须显式 `confirm_unsigned=true`；配置信任根后必须验签通过（否则 `422 plugin_signature_invalid`），无效/缺失签名拒绝。
- 校验：manifest schema/标识符/语义化版本/ABI `1.x`/limits 上限/UI 入口路径/权限词表校验；`plugin.wasm` 由 wasmtime Component 校验并可成功实例化；`ui.entry` 必须存在于包内；安装/升级前可调用 `POST /api/v1/plugins/inspect` 预览 manifest、哈希、签名状态与声明权限。
- CLI：`rspanel-ctl plugin pack --dir DIR --out FILE [--key KEY]`、`plugin verify --package FILE [--trusted-key PUB,...]`、`plugin keygen --out-dir DIR [--name NAME]`（私钥 0600）；示例插件 `examples/plugins/hello/`（`manifest.yaml` + `plugin.wasm` + `ui/` + 源码，测试/演示用打包产物在 `dist/`）。

### 2.2 Manifest schema（示意）

```yaml
id: com.example.hello            # 反向域名，唯一；小写字母/数字/._-，长度限制
name: Hello Plugin
version: 1.0.0                   # semver
description: Example plugin
author: Example
license: MIT
abi: "1.0.0"                     # 插件 ABI 版本（主版本必须为 1）
min_rspanel_version: "0.1.0"
permissions:
  - kv
  - notify
  - http:https://api.example.com
  - capability:host.metrics.read@all
  - capability:containers.read@host:<host_id>
limits:
  memory_mb: 32                  # ≤ 宿主上限 64
  timeout_ms: 3000               # ≤ 宿主上限 5000
ui:
  entry: ui/index.html           # 可选
  pages:
    - path: /
      title: Hello
```

- 权限字符串（受控词汇表）：`kv`、`notify`、`log`（默认允许，可省略）、`http:<origin>`（`http:*` 需显式高风险确认）、`capability:<capability-id>@<scope>`；`scope` 为 `all` / `host:<host_id>` / `group:<host_group_id>`。**规范能力 ID**（只读低风险白名单）：`host.metrics.read`（→ `host.metrics.snapshot`/`host.metrics.range`）、`containers.read`（→ `containers.status`/`containers.list`/`containers.stats`）、`sites.read`（→ `sites.list_servers`/`sites.status`）、`databases.read`（→ `databases.capabilities`/`databases.instances`）；映射由 `rspanel-proto` 的 `CapabilityCatalog` 维护。禁止非规范写法（如 `containers.list.read`、`container.read`、`host.metrics:read`）；不开放终端、文件写、执行命令、包管理等高风险能力。
- 权限在安装/升级时由管理员逐项确认；升级新增权限必须重新授权，否则拒绝升级或保持禁用新权限（v0.1：新权限未批准则升级失败并提示）。

## 3. Host ABI（WIT 边界）

WIT 文件已落地：`crates/rspanel-plugin/wit/rspanel-plugin.wit`（package `rspanel:plugin@1.0.0`，world `plugin`）。接口摘要见 [protocols.md](../protocols.md) §5：

**导出（插件实现）**

- `init(config)`：加载/启用时调用一次，无阻塞重活；超限/报错则标记插件 `error` 不自动启用。
- `handle(req)`：处理 UI/系统 RPC（`{ method, payload_json, host_id? }` → `{ status, payload_json }`）；涉及宿主能力调用必须显式携带目标 `host_id`；单次调用受 fuel/时间/内存限制。
- `on-event(event)`（可选）：订阅的面板事件（需 manifest 声明事件订阅权限，如 `events:job`，默认不订阅）——当前 v0.1 MVP WIT 未导出该函数，事件推送走 `plugin.notification` SSE 与 UI 桥，事件订阅列入后续。

**导入（宿主实现）**

| 接口 | 权限 | 行为/限制 |
|------|------|-----------|
| `kv` | `kv` | 按插件命名空间读写；键 ≤ 255 字节，值 ≤ 64 KiB，总配额默认 1 MiB / 10k 键；不支持列举全表（可按前缀分页） |
| `log` | 默认 | 写入宿主 tracing（字段含 plugin id，限速/长度限制，脱敏） |
| `http` | `http:<origin>` | 出站请求：仅 HTTPS（localhost 可选配置）、目标 origin 必须匹配授权、禁止元数据地址/环回/链路本地（除非显式授权）、禁止自动重定向或校验重定向目标、超时 ≤ 5s、响应 ≤ 512 KiB、请求方法白名单（GET/POST/PUT/PATCH/DELETE）、请求头过滤（Host/Authorization 可选受限） |
| `notify` | `notify` | 发送面板通知/调用已配置通知通道（受通知通道配置与速率限制）；不能读取通道凭据 |
| `capability` | `capability:<capability-id>@<all|host:ID|group:ID>` | 经 server 代理调用指定 Agent 只读能力；server 逐次解析方法映射、校验插件授权范围与调用用户对目标 `host_id` 的权限交集，以插件身份写审计（含 `host_id`），结果大小/参数 schema 校验 |

- 不向插件开放宿主文件/环境/原始网络；为兼容 Rust `wasm32-wasip2` 目标，运行时提供**最小化默认拒绝的 WASI 上下文**：无 preopen 目录（无文件系统访问）、无环境变量、无参数、stdio 关闭、默认 socket 地址策略拒绝所有连接与 DNS 查询；仅保留时钟/随机数等无宿主数据能力。宿主 host imports 才是唯一受控能力通道。
- 资源限制（已实现）：`wasmtime::Config` 开启 `consume_fuel` 与 `epoch_interruption`；每次 `init`/`handle` 重置 fuel（`timeout_ms × 20,000`）和 epoch deadline（后台 10ms 递增 epoch 线程，默认上限 5s、manifest 可下调）；`StoreLimits` 限制内存（manifest `memory_mb`，上限 `[plugin] max_memory_mb` 默认 64 MiB）、实例/内存/表数量；调用在 `spawn_blocking` 线程执行，不阻塞 server 异步 worker；trap/超限被捕获映射 `422 plugin_resource_limit`/`plugin_error`，不影响 server 主进程；发生 runtime trap/超限时自动卸载并把插件状态置 `error`、写 `plugins.disable` 系统审计（detail `auto=true`）并广播 SSE `plugin.status`（`status=error`）。同一插件 Store 经 `Mutex` 串行化，每个 Store 只允许单次进入。
- 注意：Wasmtime Component 实例在 trap 后不可再次进入；宿主自动卸载/禁用，需管理员 `enable`（重新实例化并 `init`）。插件返回的普通业务错误（`Err(string)`）映射 `422 plugin_error` 但不会自动禁用。

## 4. 生命周期与调用链

### 4.1 安装/升级/卸载

1. 上传插件包（`POST /api/v1/plugins/inspect` 或 `install` 的 JSON body 为 `{package_base64, confirm_unsigned?, granted_permissions?}`；解码包上限 32 MiB）→ Server 解包校验大小/条目/路径/manifest/ABI/声明权限/包哈希/签名策略 → 返回待授权清单或安装结果。
2. 管理员授权（`plugins:manage`）→ `granted_permissions` 必须是 manifest 声明权限的子集 → 写入 `plugins`/`plugin_permissions`（含 scope 字符串）→ 安装到 `<root>/<id>/<version>/` → 审计 `plugins.install`。
3. 启用（`POST /plugins/{id}/enable`，`plugins:manage`）：读取磁盘 wasm → wasmtime 编译实例化 → 调用 `init(config_json)`（含 plugin_id/version/granted permissions，在限额内）→ 更新 `status=enabled`、`enabled_at`，广播 SSE `plugin.status`；加载/初始化失败状态置 `error` 并保存错误摘要，审计 `plugins.enable` failure。
4. 升级（`POST /plugins/{id}/upgrade`）：要求同 plugin id、semver 版本严格更大、签名策略通过；新增权限（相对旧 manifest 声明）必须包含在 `granted_permissions`，否则 `422 plugin_new_permissions_require_grant`；旧版本启用时先加载并 `init` 新实例，成功后才原子写入新版本目录、更新 DB 元数据/权限、替换运行实例并删除旧版本目录；任何加载/初始化/写入失败保留旧运行实例/旧文件/旧状态并返回错误。审计 `plugins.upgrade`（记录 from/to version、新权限）。
5. 卸载（`DELETE /plugins/{id}?confirm=true[&purge_data=true]`，`plugins:manage`）：先卸载运行实例并删除插件目录/DB 行；KV 默认保留（重装同 id 可复用），`purge_data=true` 同时清理 `plugin_kv`；写审计 `plugins.uninstall`。

### 4.2 调用链

- 浏览器 → `POST /api/v1/plugins/{id}/rpc`（body `{method, payload?, host_id?}`；`plugins:read`+CSRF；插件必须 enabled 且已加载；`host_id` 仅允许 `local`）→ 构造带当前用户权限上下文的 `ServerHostCallbacks` → `spawn_blocking` 调用 `LoadedPlugin::call_handle` → 插件 host imports 同步阻塞回调桥接 KV/SQL、日志、HTTP、notify、capability（回调内部经 `Handle::block_on` 访问仓储/Agent）→ 返回 `{status, payload}`（HTTP 200 包装插件状态码；插件 `Err`/超限返回 422 Problem）。
- 卡死/trap 保护：epoch+fuel 中止 wasm，自动卸载/置 error 并写审计/SSE；插件 Store 串行执行，恢复需管理员 `reload`/`enable`。
- 插件 RPC 审计：`plugins.rpc`（记录 method/host_id/plugin_status/结果）；`capability` 调用每次写 `plugins.capability_call`（`actor_type=plugin`, `actor_id/name=plugin_id`，含 `host_id`、capability id、method、调用用户名与结果；不记录参数避免泄露凭据），拒绝时 `result=denied` 与原因码。
- **HTTP host import 策略**：仅 `https://`；目标 origin 必须被 `http:https://host[:port]` 或高风险 `http:*` 授权；DNS 解析后拒绝环回/私网/链路本地/元数据地址并将首个解析 IP 固定到 `curl --resolve` 防止 DNS rebinding；`curl` 参数数组（无 shell）、`--proto =https`、`--max-redirs 0`、5s 超时、请求体 ≤256KiB、响应 ≤512KiB；禁止 `Host/Content-Length/Transfer-Encoding/Connection/Authorization` 等危险头；不记录请求体。
- **KV 配额**：`plugin_kv` 键 ≤255 字节/值 ≤64KiB，单插件 ≤1 MiB 与 10,000 键（写入原子检查）；按前缀分页列举最多 1000 项。
- **notify**：校验 `notify` 授权与单次上下文 20 条速率上限，发布 SSE `plugins` topic `plugin.notification`（payload 含 plugin_id/title/message/host_id），不读取通知通道凭据。
- **capability 代理**：`rspanel-proto::capability::CapabilityCatalog` 映射只读方法白名单；必须显式传 `host_id`，校验插件 `capability:<id>@<all|host:<id>>` 授权范围、调用用户具备对应 `host:read/containers:read/sites:read/databases:read` 权限、host 仅 `local`；Agent 调用结果 ≤256KiB 并记录审计。
- 插件不能直接接触 Agent socket 或元数据库；所有数据库访问经 server 仓储并限定在插件表。

### 4.3 UI 扩展与 iframe 桥

- **唯一静态托管方案**：`GET /plugin-ui/<plugin_id>/<version>/<path>?ticket=<ui_ticket>`（存在安全入口时经 `<basePath>/plugin-ui/...`）；该路由**不依赖会话 Cookie**，只接受 `POST /api/v1/plugins/{id}/ui-ticket` 签发的短期 HMAC `ui_ticket`（绑定 user + plugin_id + version + `host_id` + 过期时间，默认 5 分钟；签发需用户已认证、`plugins:read`、CSRF、插件 `enabled`）。访问时重新校验 HMAC/过期、用户 active 且仍有 `plugins:read`、插件仍 `enabled` 且版本一致、路径仅允许 `ui/**`/`assets/**`（拒绝穿越/`plugin.wasm`）。响应设严格 CSP（`default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'none'; frame-ancestors 'self'; base-uri 'none'; form-action 'none'`），HTML `Cache-Control: no-store`，静态资源 `ETag=sha256(content)` + `If-None-Match` 304 内容哈希缓存；安全头中间件对 `/plugin-ui/` 放行同源 iframe（`X-Frame-Options: SAMEORIGIN`），不覆盖插件 CSP。不存在 `/api/v1/plugins/{id}/ui/*` 路由；未来可迁移到独立子域。
- 前端在主布局内容区以 iframe 加载：`sandbox="allow-scripts"`（**不授予** `allow-same-origin`、`allow-top-navigation`、`allow-forms`、`allow-popups` 默认），opaque origin；前端 `PluginsPage` 内嵌 `PluginFrame` 组件，按 manifest `ui.entry` 拼接 `${basePath}/plugin-ui/...`。
- 通信桥（已实现前端父页面）：主页面 ↔ iframe 通过 `postMessage`，消息 `{ source: "rspanel-plugin", pluginId, requestId, kind: "rpc"|"ready", host_id?, method?, payload? }`；父页面校验 `event.source === iframe.contentWindow`、`pluginId` 匹配、`requestId` 唯一未重用（有界 Set）、消息 ≤64KiB 与 method/schema；响应 `{source:"rspanel-host", pluginId, requestId, kind:"rpc-result", ok, result|error}` 以 `targetOrigin="*"` 发回 opaque origin（**不依赖 `event.origin`**）；插件调用的所有 API 仍经 server 用户权限/插件授权/主机范围校验，不因 iframe 放行。
- 插件页面的权限：沿用当前登录用户的权限与插件授权交集；无权时 UI 展示拒绝；涉及宿主的动作携带当前 `host_id` 并由 server 校验范围。
- 可用 host→iframe 推送事件（Job/告警/插件自身事件）通过桥；不暴露父页 DOM/Cookie/本地存储。

## 5. 数据与 API

**表**：`plugins`、`plugin_permissions`、`plugin_kv`（见 [data-model.md](../data-model.md) §3.9）；插件包文件在 `[plugin] root`（默认 `/var/lib/rspanel/plugins/<id>/<version>/`）。存储层新增 `get_plugin/insert_plugin/update_plugin_metadata/update_plugin_status/replace_plugin_permissions/delete_plugin` 与 `plugin_kv` get/set/delete/list_prefix/stats（三后端，无新迁移）。

**浏览器 API**

| 方法与路径 | 权限 | 说明 |
|------------|------|------|
| `GET /api/v1/plugins` | `plugins:read` | 已安装插件列表（含 manifest、声明/已授权权限、版本、状态、来源、签名状态、last_error、enabled_at；`runtime_enabled`）；当前未实现单独 `GET /{id}` 详情接口（列表含完整 DTO） |
| `POST /api/v1/plugins/inspect` | `plugins:manage` | 上传 base64 包校验并返回 manifest、声明权限、包哈希、签名状态、UI 入口与文件列表（不落库） |
| `POST /api/v1/plugins/install` | `plugins:manage` | JSON `{package_base64, confirm_unsigned, granted_permissions}`；返回 201 `PluginDto`；未确认 unsigned、权限未声明、已存在等拒绝 |
| `POST /api/v1/plugins/{id}/enable` / `disable` / `reload` | `plugins:manage` | 启用（编译+init）/禁用/重载（仅 enabled；失败置 error 并审计） |
| `PATCH /api/v1/plugins/{id}/permissions` | `plugins:manage` | `{permissions: [...]}` 全量替换授权（必须是声明权限子集；审计 `plugins.grant`/`plugins.revoke`） |
| `POST /api/v1/plugins/{id}/upgrade` | `plugins:manage` | JSON 同 install；要求同 id、版本更高、新增权限显式授权、签名策略通过；失败保留旧版本 |
| `DELETE /api/v1/plugins/{id}?confirm=true&purge_data=` | `plugins:manage` | 卸载（`confirm=true` 必填；默认保留 KV，`purge_data=true` 清理） |
| `POST /api/v1/plugins/{id}/rpc` | `plugins:read` + 插件启用 + 当前用户权限 ∩ 插件授权 | 请求 `{method, payload?, host_id?}`；返回 `{status, payload}`；插件 guest 错误/超限映射 422 `plugin_error`/`plugin_resource_limit`；host_id 仅 `local` |
| `POST /api/v1/plugins/{id}/ui-ticket` | `plugins:read` + 插件启用 + CSRF | 签发 5 分钟短期 `ui_ticket`（绑定 user/plugin/version/host_id/过期）；返回 ticket/expires_at/plugin_id/version |
| `GET /plugin-ui/<plugin_id>/<version>/<path>?ticket=...` | 有效 `ui_ticket`（无 Cookie 依赖） | 提供 `ui/**` 与 `assets/**` 静态资源（严格 CSP；HTML no-store；ETag/304；非 `/api/v1` 路径） |
| `GET /api/v1/plugins/{id}/kv` / `PUT/DELETE` | — | 尚未暴露 HTTP API（插件通过 host ABI 访问 KV；可选管理留给后续） |

- 事件：`plugins` topic：`plugin.status`、`plugin.notification`（含插件 ID；宿主相关含 `host_id`）；插件事件订阅（若启用）经 `on-event` 投递。
- 审计：`plugins.install/enable/disable/grant/revoke/upgrade/uninstall/rpc/capability_call`（含插件 ID、方法/能力 ID、`host_id`、结果；载荷脱敏/截断）。

## 6. 安全与测试

- 安全边界细节见 [security-model.md](../security-model.md) §3.6。已落地测试（`rspanel-plugin` 单测 + `plugins_it` + `scripts/smoke.sh`）：
  - 沙箱：插件不能访问文件/网络（除授权 host http）/环境；尝试访问被 WIT 限制（编译期接口不存在）+ 运行期 fuel/内存/超限测试。
  - 权限：未授权 `kv/http/notify/capability` 调用被拒并审计；新增权限升级需重新授权；未启用插件不可调用。
  - 稳定性：死循环/panic/trap/超内存/超大响应/并发调用排队与超时不会拖垮 server；自动禁用策略验证。
  - 包安全：路径穿越归档、超大包、非法 manifest、ABI 不匹配、签名无效/哈希不匹配拒绝。
  - UI 隔离：iframe 无同源权限；桥消息伪造/跨插件请求被拒；CSP 头检查。
- 依赖与供应链：最小示例插件与 `rspanel-ctl plugin pack/verify` 工具在 M5（`ISSUE-020`）交付，与插件宿主 MVP 同里程碑；完整 SDK/仓库在后续版本。

## 7. 验收要点（v0.1 平台基础，MVP 状态）

- 已交付示例插件 `examples/plugins/hello`（含 `plugin.wasm`、`ui/` 与打包产物）：可完成 `rspanel-ctl plugin pack/verify` → 上传 `inspect/install`（未签名确认）→ 授权/升级新增权限确认 → `enable` → RPC ping/KV/notify/capability → `ui-ticket` + iframe 加载 UI 并通过 `postMessage` 调 RPC → 禁用/卸载。
- 资源限额、`loop` 死循环超时/自动禁用、组件 trap 后不可复用/需重建、权限拒绝、签名策略（信任根强制验签、无信任根 unsigned 确认）、包路径穿越/限额/ABI/版本/权限词表测试通过；`plugins_it` 覆盖完整生命周期、UI 门票/静态资源/CSP、能力代理审计与自动禁用。
- 插件无法绕过 server 直接访问宿主系统或数据库（仅最小默认拒绝 WASI 上下文 + 受控 host imports）；capability 调用审计带 `host_id` 且 actor 为 plugin；UI 桥验证 `event.source`/pluginId/requestId 与消息大小。
- `rspanel-proto::capability` 维护 `CapabilityCatalog`，WIT 与文档一致；v0.1 未实现 `on-event` 事件订阅与独立 KV HTTP 管理 API（后续）。

## 8. 后续规划

- 插件开发 SDK/CLI（Rust/TS）、公共/私有插件仓库与签名信任体系、更丰富 host ABI（定时任务、配置页 schema、通知通道扩展）、独立进程/独立用户插件宿主、WASM UI 组件（非 iframe）评估、插件级资源配额与监控。
