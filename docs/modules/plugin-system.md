# 插件系统模块（plugin-system）

> 实现状态（v0.1.0 未发布）：已实现插件 manifest/权限/签名策略校验库、UI ticket HMAC、列表/UI ticket 接口与页面；WASM 运行时、安装/启停/卸载与 iframe 桥待完成。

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

- 安装解压限制：总大小（默认 ≤ 32 MiB）、条目数（≤ 1000）、路径安全（拒绝 `..`/绝对路径/符号链接）；解压到受管目录 `/var/lib/rspanel/server/plugins/<id>/<version>/`（`rspanel` 属主，权限受控）。
- 校验：manifest schema（serde 拒绝未知字段）、`plugin.wasm` 为合法 Component 且不含禁用特性、ABI 主版本兼容、包 SHA-256 记录。**唯一签名策略**：未配置信任根（`trusted_signing_keys` 为空）时允许安装未签名包，但 `signature_status=unsigned` 且必须管理员显式确认；一旦配置信任根，必须验签通过，签名无效/未知/缺失一律拒绝安装或升级。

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

WIT 文件规划位置：`crates/rspanel-plugin/wit/rspanel-plugin.wit`。接口摘要见 [protocols.md](../protocols.md) §5：

**导出（插件实现）**

- `init(config)`：加载/启用时调用一次，无阻塞重活；超限/报错则标记插件 `error` 不自动启用。
- `handle(req)`：处理 UI/系统 RPC（`{ method, payload_json, host_id? }` → `{ status, payload_json }`）；涉及宿主能力调用必须显式携带目标 `host_id`；单次调用受 fuel/时间/内存限制。
- `on-event(event)`（可选）：订阅的面板事件（需 manifest 声明事件订阅权限，如 `events:job`，默认不订阅）。

**导入（宿主实现）**

| 接口 | 权限 | 行为/限制 |
|------|------|-----------|
| `kv` | `kv` | 按插件命名空间读写；键 ≤ 255 字节，值 ≤ 64 KiB，总配额默认 1 MiB / 10k 键；不支持列举全表（可按前缀分页） |
| `log` | 默认 | 写入宿主 tracing（字段含 plugin id，限速/长度限制，脱敏） |
| `http` | `http:<origin>` | 出站请求：仅 HTTPS（localhost 可选配置）、目标 origin 必须匹配授权、禁止元数据地址/环回/链路本地（除非显式授权）、禁止自动重定向或校验重定向目标、超时 ≤ 5s、响应 ≤ 512 KiB、请求方法白名单（GET/POST/PUT/PATCH/DELETE）、请求头过滤（Host/Authorization 可选受限） |
| `notify` | `notify` | 发送面板通知/调用已配置通知通道（受通知通道配置与速率限制）；不能读取通道凭据 |
| `capability` | `capability:<capability-id>@<all|host:ID|group:ID>` | 经 server 代理调用指定 Agent 只读能力；server 逐次解析方法映射、校验插件授权范围与调用用户对目标 `host_id` 的权限交集，以插件身份写审计（含 `host_id`），结果大小/参数 schema 校验 |

- 禁止 WASI 文件系统/环境变量/网络 socket；host 不暴露原始文件/进程/环境。
- 资源限制：`wasmtime::Config` 开启 fuel 或 epoch 超时（每次调用默认 5s，manifest 可下调）、内存上限（默认 64 MiB，manifest 可下调），限制组件实例/表/栈大小；调用在阻塞线程池或独立任务执行并设外层超时；组件 trap/超限被捕获，返回 `plugin_error`/`plugin_resource_limit`，不影响 server 主进程；连续失败可自动禁用插件并写审计/告警（策略可配置）。
- 并发：同一插件实例调用串行化或池化（v0.1 每插件串行执行，防止状态竞争；请求排队上限与超时）；UI RPC 与事件回调共用限制。

## 4. 生命周期与调用链

### 4.1 安装/升级/卸载

1. 上传插件包 → Server 解压到临时目录（大小/条目/路径安全限制）→ manifest/schema/ABI/包哈希/签名策略校验 → 解析权限列表（含主机范围）→ 展示权限与来源确认页。
2. 管理员授权（`plugins:manage`）→ 写入 `plugins`/`plugin_permissions`（包含主机范围字符串）→ 移动到插件目录 → 记录审计 `plugins.install`/`plugins.grant`。
3. 启用（`plugins.enable`）：创建 wasmtime 实例 → 调用 `init`（在限制内）→ 更新状态 `enabled`，广播 SSE `plugins.status`。初始化失败状态置 `error`，记录错误摘要。
4. 升级：校验目标版本 ABI 兼容与权限差异（新增权限需重新确认）；短暂停用旧版本 → 加载新版本 → 失败回滚旧版本文件与状态；迁移/兼容由插件自行处理（KV 格式由插件负责）。
5. 卸载：停用 → 删除插件文件（`plugins:manage` 确认）；KV 数据默认保留（或请求 `purge_data=true` 删除并确认），写审计 `plugins.uninstall`。

### 4.2 调用链

- 浏览器 → `POST /api/v1/plugins/{id}/rpc`（请求体含 `method/payload/host_id?`；校验用户主机范围 + 插件启用 + 插件授权）→ `PluginManager::call(id, method, payload, host_id)` → wasmtime 调用 `handle`（受限额）→ 插件 host call 回调桥接到宿主实现（HTTP/KV/notify/capability）→ 返回结果。
- 插件 RPC 审计：`plugins.rpc`（可按采样/白名单记录，避免刷屏）；`capability:*` 等宿主能力调用必须记录审计（插件为 actor，含 `host_id`/能力 ID/结果）。
- 插件不能直接接触 Agent socket 或元数据库；所有数据库访问经 server 仓储并限定在插件表。

### 4.3 UI 扩展与 iframe 桥

- **唯一静态托管方案**：`GET /plugin-ui/<plugin_id>/<version>/<path>?ticket=<ui_ticket>`；该路由**不依赖会话 Cookie**，只接受 `POST /api/v1/plugins/{id}/ui-ticket` 签发的短期 HMAC `ui_ticket`（绑定 user + plugin_id + version + 当前 host_id 上下文 + 过期时间，默认 5 分钟；需用户已认证、有插件读取权限、插件启用）。响应设严格 CSP（`default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'` 等）、HTML `Cache-Control: no-store`；静态资源按内容哈希缓存。不存在 `/api/v1/plugins/{id}/ui/*` 路由；未来可迁移到独立子域（[multi-host.md](../multi-host.md) 与 security-model 记录）。
- 前端在主布局内容区以 iframe 加载：`sandbox="allow-scripts"`（**不授予** `allow-same-origin`、`allow-top-navigation`、`allow-forms`、`allow-popups` 默认），opaque origin。
- 通信桥：主页面 ↔ iframe 通过 `postMessage`，消息 `{ source: "rspanel-plugin", pluginId, requestId, kind: "rpc"|"event"|"ready", host_id?, method?, payload? }`；父页面必须校验 `event.source === iframe.contentWindow`、`pluginId` 匹配、`requestId` 唯一未重用、消息大小与 schema（**不依赖 `event.origin`**，opaque origin 该值为 `"null"`）；插件调用的所有 API 仍经 server 用户权限/插件授权/主机范围校验，不因 iframe 放行。
- 插件页面的权限：沿用当前登录用户的权限与插件授权交集；无权时 UI 展示拒绝；涉及宿主的动作携带当前 `host_id` 并由 server 校验范围。
- 可用 host→iframe 推送事件（Job/告警/插件自身事件）通过桥；不暴露父页 DOM/Cookie/本地存储。

## 5. 数据与 API

**表**：`plugins`、`plugin_permissions`、`plugin_kv`（见 [data-model.md](../data-model.md) §3.9）；插件包文件在 `/var/lib/rspanel/server/plugins/`。

**浏览器 API**

| 方法与路径 | 权限 | 说明 |
|------------|------|------|
| `GET /api/v1/plugins` / `{id}` | `plugins:read` | 已安装插件列表/详情（版本、状态、权限、来源、签名状态） |
| `POST /api/v1/plugins/install` | `plugins:manage` | 上传安装（multipart 或先上传包再确认）；返回待授权清单或直接安装（含 `granted_permissions` 确认） |
| `POST /api/v1/plugins/{id}/enable` / `disable` | `plugins:manage` | 启用/禁用（限制/错误处理） |
| `PATCH /api/v1/plugins/{id}/permissions` | `plugins:manage` | 授权/撤销权限（含主机范围；高风险确认；写审计） |
| `POST /api/v1/plugins/{id}/upgrade` | `plugins:manage` | 升级（返回新增权限确认流程；签名策略拒绝无效包） |
| `DELETE /api/v1/plugins/{id}` | `plugins:manage` | 卸载（`purge_data` 可选确认） |
| `POST /api/v1/plugins/{id}/rpc` | 插件启用 + 当前用户权限 + 插件授权（含主机范围） | 请求 `{method, payload, host_id?}`；调用插件 `handle`（方法/载荷限制） |
| `POST /api/v1/plugins/{id}/ui-ticket` | 插件启用 + `plugins:read` + 当前用户权限 | 签发短期 `ui_ticket`（绑定 user/plugin/version/host_id/过期）用于 iframe 加载 |
| `GET /plugin-ui/<plugin_id>/<version>/<path>?ticket=...` | 有效 `ui_ticket`（无 Cookie 依赖） | 提供插件 UI 静态资源（严格 CSP；HTML no-store；非 `/api/v1` 路径） |
| `GET /api/v1/plugins/{id}/kv` / `PUT/DELETE` | `plugins:read`/`plugins:manage` | 可选的插件数据管理（默认不暴露给普通页面） |
| `POST /api/v1/plugins/{id}/reload` | `plugins:manage` | 重新加载（升级/调试） |

- 事件：`plugins` topic：`plugin.status`、`plugin.notification`（含插件 ID；宿主相关含 `host_id`）；插件事件订阅（若启用）经 `on-event` 投递。
- 审计：`plugins.install/enable/disable/grant/revoke/upgrade/uninstall/rpc/capability_call`（含插件 ID、方法/能力 ID、`host_id`、结果；载荷脱敏/截断）。

## 6. 安全与测试

- 安全边界细节见 [security-model.md](../security-model.md) §3.6。关键测试：
  - 沙箱：插件不能访问文件/网络（除授权 host http）/环境；尝试访问被 WIT 限制（编译期接口不存在）+ 运行期 fuel/内存/超限测试。
  - 权限：未授权 `kv/http/notify/capability` 调用被拒并审计；新增权限升级需重新授权；未启用插件不可调用。
  - 稳定性：死循环/panic/trap/超内存/超大响应/并发调用排队与超时不会拖垮 server；自动禁用策略验证。
  - 包安全：路径穿越归档、超大包、非法 manifest、ABI 不匹配、签名无效/哈希不匹配拒绝。
  - UI 隔离：iframe 无同源权限；桥消息伪造/跨插件请求被拒；CSP 头检查。
- 依赖与供应链：最小示例插件与 `rspanel-ctl plugin pack/verify` 工具在 M5（`ISSUE-020`）交付，与插件宿主 MVP 同里程碑；完整 SDK/仓库在后续版本。

## 7. 验收要点（v0.1 平台基础）

- 可用最小示例插件（M5）完成：打包（含 manifest）→ 上传安装 → 授权（含主机范围）→ 启用 → `ui-ticket` + iframe 调用 RPC 显示 → KV 读写 → 通知/HTTP（允许域名）→ 禁用/卸载。
- 资源限额、权限/主机范围拒绝、错误恢复、签名策略（未配置信任根时 unsigned 确认；配置后强制验签）测试通过。
- 插件无法绕过 server 直接访问宿主系统或数据库；所有能力调用有审计记录并带 `host_id`；UI 桥 `event.source`/pluginId/requestId 伪造测试通过。
- ABI 版本兼容检查与升级流程（含新增权限拒绝/确认）验证；文档、WIT 接口与 `CapabilityCatalog` 一致。

## 8. 后续规划

- 插件开发 SDK/CLI（Rust/TS）、公共/私有插件仓库与签名信任体系、更丰富 host ABI（定时任务、配置页 schema、通知通道扩展）、独立进程/独立用户插件宿主、WASM UI 组件（非 iframe）评估、插件级资源配额与监控。
