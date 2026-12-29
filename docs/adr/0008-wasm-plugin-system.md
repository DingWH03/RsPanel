# ADR-0008: 插件采用 WASM Component Model 沙箱

- 状态：Accepted
- 日期：2026-12-29
- 相关文档/代码：[modules/plugin-system.md](../modules/plugin-system.md)、[protocols.md](../protocols.md) §5、[security-model.md](../security-model.md) §3.6

## 背景

RsPanel 需要可扩展机制（用户明确选择 **WASM 插件系统**）以扩展面板功能、通知/交互页面等，同时保持非特权 server + root Agent 的安全边界。插件来自第三方，可能包含漏洞或恶意行为；不能允许其直接访问宿主文件/网络/root 能力或破坏 server 进程。需要定义运行时、包格式、权限模型、host ABI 与 UI 扩展隔离。

## 决策

- **运行时**：`wasmtime` + WASM Component Model（WIT 定义 host ABI，主版本 1）；禁用 WASI 文件系统/环境变量/网络 socket；仅通过受控 host imports 访问资源。
- **包格式 `.rspanel-plugin`**（tar+zstd）：`manifest.yaml`（id/version/abi/permissions/limits/ui）、`plugin.wasm` 组件、可选 `ui/` 与 `assets/`、可选 `signature.ed25519`。解压与 manifest 严格校验（大小/条目/路径/ABI/签名）。
- **权限模型**：manifest 声明权限，管理员安装/升级时逐项授权；默认无权限；权限词汇表：`kv`、`notify`、`log`（默认）、`http:<origin>`/`http:*`（高风险显式确认）、`capability:<capability-id>@<scope>`（`scope`=`all`/`host:<host_id>`/`group:<host_group_id>`，规范能力 ID 如 `host.metrics.read`、`containers.read`、`sites.read`、`databases.read`，由 `CapabilityCatalog` 映射到 Agent 方法；经 server 代理并逐次校验插件授权与用户主机权限交集并审计）。高风险能力（终端、文件写、命令执行、包管理）不向插件开放。
- **签名策略**：未配置信任根时允许未签名包但标记 `unsigned` 并要求管理员显式确认；配置信任根后必须验签，无效/未知签名拒绝安装/升级。
- **资源限制**：fuel/epoch 超时（默认 5s，manifest 可下调）、内存上限（默认 64 MiB）、响应大小与 KV 配额、并发/队列上限；trap/超时/panic 隔离为 `plugin_error`/`plugin_resource_limit`，可自动禁用并告警。
- **运行位置**：插件宿主嵌入非特权 `rspanel-server`（`rspanel-plugin` crate）；即使发生沙箱逃逸也只获得 `rspanel` 用户权限而非 root；不访问 Agent socket/元数据库（所有能力经 server API 层校验）。插件独立进程隔离列为后续演进选项。
- **UI 扩展**：唯一静态路由 `GET /plugin-ui/<plugin_id>/<version>/<path>?ticket=<ui_ticket>`（不依赖会话 Cookie；短期 HMAC ticket 由 `POST /api/v1/plugins/{id}/ui-ticket` 签发，绑定 user/plugin/version/host_id/过期），在 `sandbox="allow-scripts"`（无 `allow-same-origin`，opaque origin）iframe 中运行；父页面通过 `postMessage` 桥调用受限 RPC，校验 `event.source === iframe.contentWindow`、pluginId、requestId、权限与当前 `host_id`（不依赖 opaque origin 的 `event.origin`）；不向 iframe 暴露 Cookie/父页面 DOM。
- **生命周期**：安装/授权/启停/升级（新增权限需重新授权）/卸载（KV 默认保留，可显式清理）；全部操作写审计；调用链写调用/能力审计（可按策略采样避免刷屏，能力调用必记）。

## 后果

### 正面

- 强隔离与显式权限降低第三方代码风险；插件不会直接接触 root Agent 或宿主系统。
- 组件模型提供清晰、可版本化的 ABI（WIT），便于跨语言插件（Rust 优先，可扩展其他语言）。
- 与内置模块/应用模板职责分离，server 可选择性启用/禁用插件。

### 代价/风险

- 同进程 wasmtime 仍是安全依赖（沙箱逃逸风险）；资源隔离在同进程内需靠 fuel/内存限制与调度，可能影响 server 延迟。
- 组件模型/WIT 生态较新，开发门槛高于 JS 脚本；v0.1 ABI 能力有限，复杂扩展需等待后续版本。
- 权限授权/升级流程与 UI 沙箱桥增加实现与测试成本；无公共插件市场时生态起步慢。

### 缓解

- 严格 host ABI（无 WASI FS/网络）、权限白名单、默认无权限、签名校验、资源限额与自动禁用；同进程逃逸边界在安全模型中明确。
- 提供最小示例插件与打包/校验 CLI（M5），文档给出权限与最佳实践；后续评估独立插件进程。
- 安全测试覆盖未授权调用、超限、死循环、非法包与 iframe 桥伪造。

## 备选方案

| 方案 | 放弃原因 |
|------|----------|
| 原生动态库插件（.so，进程内 dlopen） | 无沙箱、ABI 脆弱、崩溃会带崩 server；无法安全限制权限 |
| 外部进程 + JSON-RPC 打包脚本 | 隔离好但跨平台分发/依赖管理复杂；用户明确选择 WASM 插件系统 |
| Node/JS 脚本（QuickJS/Deno） | 权限与资源隔离需自建；与 Rust 技术栈和组件模型方向不一致 |
| 仅内置功能（不做插件） | 不满足用户对 WASM 插件扩展机制的要求 |

## 验证

- 自动测试/检查：打包/解压/签名/manifest/ABI 校验；未授权 host call 拒绝；fuel/内存/超时/死循环隔离；iframe 桥来源与请求校验；插件 RPC 权限与审计；示例插件端到端测试。
- 手工/跨平台待验证项：在 Debian/Ubuntu、Fedora 系、Arch 的 arm64/x86_64 环境运行示例插件与资源限制验证。
