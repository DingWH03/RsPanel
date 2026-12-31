# RsPanel 安全模型

本文定义 RsPanel 的资产、信任边界、威胁假设、安全控制与已知边界。安全相关默认值与实现约束必须与本文一致；安全策略变化需要新增 ADR 并同步本文、[multi-host.md](multi-host.md)、[protocols.md](protocols.md) 与测试。

## 1. 资产

| 资产 | 说明 | 影响 |
|------|------|------|
| 宿主系统控制权 | root 权限操作（服务、包、配置、防火墙、容器、数据库、文件、终端） | 最高：完全失陷 |
| 控制面与机群信任 | server 持有的主密钥、Gateway CA 私钥、所有主机证书/连接与权限 | 最高：可影响全部纳管主机 |
| 面板管理员凭据 | 密码、TOTP secret、会话 Cookie、CSRF token、API Token | 高：可进一步操作宿主 |
| 托管凭据 | 数据库管理员口令、TLS 私钥、ACME 账户密钥、通知渠道凭据、应用变量、Gateway CA/服务端密钥 | 高：横向影响被托管服务/主机 |
| 元数据库 | 用户、角色/主机范围、设置、审计、主机/站点/数据库/应用登记 | 高：完整性与机密性 |
| 审计日志 | 操作记录与责任追踪 | 中高：完整性与不可抵赖 |
| 插件代码与数据 | WASM Component（wasmtime）插件、最小默认拒绝 WASI 上下文、授权（含主机范围）与 KV、签名策略、插件 UI sandbox iframe | 中高：沙箱逃逸/资源耗尽/权限滥用/跨主机越权/签名绕过/SSRF |
| 面板可用性 | Web 服务、Agent、Agent Gateway | 中：拒绝服务影响运维 |

## 2. 信任边界与假设

```mermaid
flowchart LR
    subgraph Untrusted["不可信网络"]
        B["浏览器 / API 客户端"]
    end
    subgraph Edge["边界 1：HTTPS / 反向代理"]
        RP["Caddy/Nginx TLS 终止<br/>（部署者负责）"]
    end
    subgraph Server["边界 2：rspanel-server（非特权用户 rspanel）"]
        API["API / 会话 / RBAC(主机范围) / CSRF"]
        PLUG["WASM 插件沙箱 + UI ticket"]
        STORE["仓储 / 密钥信封"]
        DB[("元数据库")]
        ACL["AgentRegistry / 本地 UDS 客户端"]
    end
    subgraph GW["边界 3：Agent Gateway（mTLS 7443，M7+）"]
        G["注册/审批接口<br/>证书 SAN/吊销校验<br/>多路复用帧 / 流控"]
    end
    subgraph Local["边界 4a：本地 UDS（0660 root:rspanel）"]
        SOCK["SO_PEERCRED 校验 UID=rspanel"]
    end
    subgraph Remote["边界 4b：远程主机（root Agent，出站 mTLS）"]
        RA["rspanel-agent<br/>证书 SAN=urn:rspanel:host:ID<br/>操作日志/围栏/回滚事务"]
        HOSTR["远程宿主系统"]
    end
    subgraph Host["边界 5：本地宿主系统"]
        MOD["受控系统模块<br/>files/pkg/sites/db/container/security"]
    end
    B -->|HTTPS| RP --> API
    API --> STORE --> DB
    API --> PLUG
    API --> ACL
    ACL -->|UDS| SOCK --> MOD --> Host
    ACL -->|GatewayTransport| G
    G -.->|Agent 主动出站 mTLS WSS| RA --> HOSTR
```

**信任假设**

1. 安装了 RsPanel 的主机操作系统（内核、systemd、包管理器、root 账号）是可信基础；root 被攻陷不在本模型保护范围内。远程主机的 root 被攻陷同样只视为该主机失陷（但有 §3.3 横向与凭据边界）。
2. 部署者负责反向代理 TLS、主机防火墙与 Gateway 网络暴露范围；默认配置只监听 `127.0.0.1:7080`，面向不可信网络必须启用 HTTPS。Gateway 默认关闭，仅启用多机时监听 mTLS 7443 并对受管主机网段/VPN 开放。
3. `rspanel-server` 进程与 `rspanel` 用户被攻陷是**需要考虑**的威胁（尤其插件沙箱逃逸/依赖漏洞）；攻击者不应直接获得本地宿主 root，但可读取该用户可访问的元数据库与主密钥（§7 已知边界），并可经白名单能力调用本地 Agent；若启用多机且控制面/Gateway 被完全控制，攻击者可影响已连接/已注册的远程主机（§3.3 信任根结论）。
4. 本地 Agent 只信任来自 `rspanel` 用户经 UDS 的请求并进行本地安全校验，不重新执行用户级 RBAC；远程 Agent 只信任持有合法主机证书且经 Gateway 转发、`host_id` 匹配的请求。
5. 插件代码不可信；按沙箱与最小权限（含主机范围）处理。
6. 浏览器环境不可信（XSS 可来自恶意内容/依赖）；会话凭据采用 HttpOnly Cookie，避免脚本直接读取；插件 UI 运行在无同源权限的 sandbox iframe。

## 3. 威胁与控制

### 3.1 身份认证与会话

| 威胁 | 控制 |
|------|------|
| 弱口令/爆破 | 密码强度策略（≥10 字符、弱口令拒绝）；登录按用户名+IP 与 IP 双维度限速/退避；不返回用户是否存在差异 |
| 凭据泄露 | Argon2id（随机盐、合理 m/t/p）；登录/改密响应与日志不含口令；TOTP secret 加密存储；密码/Token 只存哈希 |
| 会话劫持 | 随机会话 token（≥256 bit），DB 仅存哈希；Cookie `HttpOnly`/`SameSite=Strict`/HTTPS `Secure`；空闲/绝对超时；支持撤销全部会话 |
| CSRF | `SameSite=Strict` + `X-Rspanel-CSRF` + 同源 `Origin/Referer` 校验；Bearer Token 无 Cookie 不要求 CSRF |
| XSS | React 默认转义；禁止未净化 `dangerouslySetInnerHTML`；CSP 限制脚本源；插件 UI 在无 `allow-same-origin` 的 sandbox iframe 中运行（严格插件 CSP `frame-ancestors self`、HTML no-store、静态 ETag、仅托管 `ui/**`/`assets/**`）并通过 `event.source`+pluginId+requestId+大小校验的 postMessage 桥通信；UI ticket 绑定 user/plugin/version/host/5 分钟过期且访问时复核用户权限与插件状态 |
| 点击劫持 | `X-Frame-Options: DENY` / CSP `frame-ancestors 'none'`（插件页面由独立 iframe 隔离） |
| 开放重定向/缓存泄露 | API `Cache-Control: no-store`；不使用未校验跳转；插件 UI 带 `no-store` + 短时 ticket |
| 首次初始化被抢注 | 必须由本机 root 生成一次性 setup token；无有效 token 不可创建首个用户；初始化后永久关闭 |
| API Token 泄露 | 只显示一次；仅存哈希；scopes 默认只读；`host_scope` 限制主机范围；按用户权限 ∩ token 权限 ∩ 主机范围；可过期/撤销；审计记录 token id 前缀 |
| 登录限速/锁定被滥用 | 按用户+IP 与 IP 上限结合退避，不永久锁定唯一管理员（提供 CLI 恢复） |

### 3.2 授权（RBAC）与审计

- 所有 `/api/v1` 路由（除健康检查与认证入口）必须显式声明权限；默认拒绝（新增路由未声明权限无法访问）。
- 权限判断在 server 集中执行：路由级权限 + 服务层资源/状态/主机范围校验（目标存在、版本兼容、危险操作确认参数、不允许删除最后一个全局 SuperAdmin）。
- **主机范围**：角色绑定 `scope_type`（`global`/`host_group`/`host`）、API Token `host_scope_json`、插件 `capability:<id>@<scope>`；有效权限为并集/交集规则（[multi-host.md](multi-host.md) §6）。v0.1 全部为全局/`local`，M7/M8 起强制按主机校验；WebSocket/SSE/文件流入口同样校验主机范围。
- 审计覆盖：登录/登出/失败、用户/角色/Token/主机范围变更、主机注册/审批/轮换/吊销/退役/升级、终端会话开始/结束、文件写/删除/权限修改/敏感下载、站点/数据库/容器/应用/防火墙/SSH 变更、插件安装/授权/能力调用、设置/密钥/CA 操作。审计记录 `host_id`、`request_id`、`job_id` 与脱敏详情；只读接口与导出需要 `audit:read`。
- 审计为追加写；保留策略可配置；导出动作本身写审计。

### 3.3 Server ↔ Agent 边界与多机信任模型

**本地（UDS）**

| 威胁 | 控制 |
|------|------|
| 本地其他用户伪装成 server | `/run/rspanel` 目录 `0750 root:rspanel`（由 packaging tmpfiles 创建），socket `0660 root:rspanel`；Agent 用 `SO_PEERCRED` 校验对端 UID == `rspanel`（`allowed_uid` 可配置）；不监听 TCP |
| 恶意/被攻陷 server 调用任意命令 | 无通用 shell/exec 能力；能力白名单；参数结构校验；外部命令参数数组（禁止 shell 拼接）与 `--` 隔离 |
| 路径穿越/符号链接逃逸 | `rspanel-fs` 安全路径解析（`openat2`/`cap-std`/`O_NOFOLLOW` 逐段）；受管配置路径固定前缀；越界返回 `path_outside_scope` 并记录 |
| 命令/模板注入 | 不接受 shell 片段；配置模板变量 schema 校验/转义；应用模板变量与 compose 结构校验 |
| 协议错配/伪造 | 强类型 JSON-RPC schema/大小上限；协议版本握手；未知字段拒绝/忽略按 schema 约定 |
| 重放/并发冲突 | `expected_version`/ETag；Agent 操作日志 + `operation_id`/`fencing_token`；旧 token 返回 `stale_operation`；不依赖时间戳授权 |
| DoS/资源耗尽 | 请求体/响应/并发连接上限；子进程超时与 kill；流式背压/限速；Job 并发限额 |

**远程（Agent Gateway，M7+）**

| 威胁 | 控制 |
|------|------|
| 冒充远程 Agent / 伪造 host_id | TLS 1.3 + mTLS；客户端证书由控制面内部 CA 签发，SAN=`urn:rspanel:host:<host_id>`；Gateway 校验证书链、有效期、吊销列表与 `hosts` 登记状态，连接绑定 host_id；Agent 请求 `meta.host_id` 必须与证书 SAN 一致（`host_mismatch`） |
| 注册 token 泄露/重放 | 一次性、高熵、TTL 10 分钟、哈希存储、绑定主机组/标签与 `auto_approve`；默认需管理员审批；注册接口限速；已用/过期拒绝 |
| 中间人/服务端伪造 | Agent 校验 Gateway 服务端证书（公共 CA 或内部 CA `ca_file`）与主机名；禁止跳过证书校验；均可配置主机名固定（SNI） |
| 证书泄露/长期有效 | 证书 90 天有效，到期前 14 天自动轮换；支持管理员吊销（实时检查 `host_revoked_certificates`）；退役/禁用立即断连并拒绝；Agent 私钥 root 0600 |
| 控制面 CA 私钥泄露 | CA 私钥 `/etc/rspanel/gateway/ca.key` root 0600，最小权限访问（M7 设计评审确认由 Gateway 受限进程/helper 持有，避免普通 server 逻辑任意读取）；备份加密离线；支持 CA 交叉轮换；泄露可按应急流程吊销/轮换全部主机证书 |
| 远程 Agent 被攻陷 | 只能以其主机身份执行白名单能力；不能伪造其他 host_id、访问控制面元数据库或直接连接其他 Agent；Server 可吊销证书/断连；主机侧最小化受管内容与本地审计链路 |
| Gateway 暴露/DoS | 默认关闭；仅启用多机时监听 7443，防火墙限制受管主机网段/VPN；不置于普通 HTTP 反代之后；每主机连接数/帧速率/未完成请求/注册接口限流；畸形帧/超大帧关闭连接并记录；TLS 终端直连 |
| **单控制面失陷（信任根）** | **明确接受**：单 server 持有 CA/主密钥/所有连接与权限，完全失陷时可对已注册主机执行白名单 root 能力。缓解：server systemd 沙箱、CA 私钥最小权限/隔离、主机范围 RBAC/Token/插件授权、Agent 操作围栏/回滚/本地日志、可选审计转发、主机侧 break-glass。多控制面 HA/HSM 不在当前范围（新 ADR） |
| 降级/版本偏斜 | `protocol_version` + `min/max_server_version` + 方法级能力；不兼容拒绝并告警；滚动升级校验签名 Agent-only 包，失败回滚 |

### 3.4 宿主系统操作安全

- **受管资源边界**：站点配置只写受管 include 目录与受管证书目录；数据库只操作登记实例；容器只操作 Docker 引擎与受管 stack 目录；防火墙只通过受支持后端修改；控制面不保存受管宿主绝对路径（由 Agent 解析并回传观察值）。
- **变更安全模式**：统一 “校验 → 备份 → 应用 → 健康检查 → 失败回滚”。SSH 变更待确认事务原子持久化到 `/var/lib/rspanel/agent/pending/`（root 0600），Agent 启动时恢复/回滚；控制面/网络中断不影响本地回滚。防火墙保存快照并提示断连风险。
- **SSH 加固**：仅通过受管配置片段修改白名单项（端口、PasswordAuthentication、PermitRootLogin 等）；`sshd -t` 通过才应用；确认 token 一次性、有 TTL、绑定当前配置哈希；不暴露任意 sshd 配置编辑。
- **进程/服务**：systemd 单元/动作白名单；进程结束 PID 校验与确认；禁止参数注入 systemctl。
- **包管理**：仅安装/移除受支持仓库中的包名（字符集校验）；非交互环境；不执行任意仓库脚本。
- **数据库操作**：不在命令行传递明文密码（`--defaults-extra-file`/stdin/环境变量/受保护临时文件 0600 并清理）；标识符白名单校验 + 固定 DDL 模板；删除/清空二次确认。
- **容器**：Compose 结构校验；内置模板禁止危险宿主挂载（`/var/run/docker.sock`、`/`、`/etc` 等与 privileged）；用户自定义 stack 高风险字段需显式高级确认；exec/终端受权限与超时约束；不自动信任外部模板脚本（v0.1 仅内置模板，外部源 v0.2）。
- **终端**：`terminal:use` + 主机范围；创建时绑定 `host_id`；审计开始/结束（不记录按键）；空闲/最长时长限制；输出有界缓冲；默认不录制内容。
- **文件**：路径能力模型；上传流式限大小与配额；临时目录 0700；归档限制条目/大小/压缩比并拒绝 `..`/绝对路径/设备文件，清除 setuid/setgid；响应头清洗防注入；符号链接不越界。
- **Web 站点/ACME**：HTTP-01 挑战路径受控；域名/上游格式校验；日志读取限长；ACME 账户密钥加密；证书私钥不入控制面元数据/日志（可选加密备份引用）。

### 3.5 敏感数据与密钥管理

- **主密钥**：`/var/lib/rspanel/server/master.key`（32 字节 CSPRNG，0600 `rspanel`）；支持配置外部密钥文件/环境 secret；可备份但不在 UI 显示；丢失则已加密凭据不可恢复。
- **信封加密**：每条秘密独立 24 字节随机 nonce，XChaCha20-Poly1305，AAD=`secret:<id>:<kind>`，`key_version` 支持轮换；明文仅在内存短暂存在并 `zeroize`；`Debug` 脱敏。
- **凭据展示**：DTO 只返回 `has_password`/掩码/`secret_id`；查看/复制明文需 `secrets:reveal` + 主机范围 + 一次性接口 + 审计；不缓存响应。
- **Gateway CA/服务端密钥**：CA 私钥 root 0600（独立备份、最小权限访问/进程隔离）；服务端 TLS 私钥 0600 root；Agent 私钥 0600 root；证书私钥自动轮换；不在 API/日志/普通备份中导出。
- **日志/审计脱敏**：字段名白名单/显式标注；禁止在 URL query 传递敏感值；错误不回显 SQL/内部路径/栈。
- **配置权限**：`server.toml` root:rspanel 0640（含数据库密码时 0600 或使用 0600 EnvironmentFile）；`agent.toml` root:root 0600；`config/*.toml` 在 `.gitignore` 忽略，仅提交 `*.example`/`*.toml.example`。

### 3.6 WASM 插件安全

- 运行时（已实现）：`wasmtime 52` Component Model，仅在非特权 `rspanel-server` 进程内运行，不进入 Agent/root；无宿主文件/环境/原始网络，WASI 仅提供最小默认拒绝上下文（无 preopen/环境/参数/stdio，socket 地址与 DNS 默认全部拒绝）；仅暴露受控 host imports（kv/log/http/notify/capability）。
- 权限：manifest 声明权限，安装/升级时管理员逐项授权（`granted_permissions` 必须是声明子集）；默认无权限；`capability:<id>@<scope>` 带主机范围，Server 逐次校验插件 scope 与调用用户权限交集（`host:read/containers:read/sites:read/databases:read`）；高风险写入/终端/文件/包管理不开放；capability 调用以 plugin actor 写 `plugins.capability_call` 审计（不记录参数）。
- 资源限制（已实现）：fuel+epoch 超时（默认 5s，manifest 可下调，10ms epoch tick）、StoreLimits 内存上限（默认 64 MiB，manifest 可下调）、实例/内存/表限制；响应 ≤256KiB、KV 1MiB/10k 键与键值长度、notify 单次 20 条速率、HTTP 5s/512KiB；超限/trap 返回 `plugin_error`/`plugin_resource_limit` 并自动卸载置 `error`（系统 `plugins.disable` 审计 + SSE），插件 Store Mutex 串行且 trap 后需重建实例。
- 包完整性（已实现）：`.rspanel-plugin`（tar+zstd）解压限制（32MiB/1000 条目/16MiB 单文件、仅普通文件、路径穿越/链接/未知目录拒绝）；manifest schema/标识符/semver/ABI/limits/UI 入口/权限词表严格校验；签名策略——未配置信任根时允许未签名但标记 `unsigned` 并要求管理员显式 `confirm_unsigned=true`，配置信任根后强制 Ed25519 验签并拒绝无效/未知/缺失签名；规范内容哈希 `sha256` 记录。
- HTTP 出站（已实现）：仅 HTTPS、origin 必须匹配 `http:<origin>` 或显式高风险 `http:*`、DNS 解析后拒绝私网/环回/链路本地/元数据并固定解析 IP（`curl --resolve` 防 rebinding）、禁止重定向、危险头（Host/Content-Length/Transfer-Encoding/Connection/Authorization 等）拒绝、无 shell 参数数组、不记录请求体。
- UI 隔离（已实现）：唯一静态路径 `/plugin-ui/<plugin_id>/<version>/<path>?ticket=...`（无 Cookie 认证；安全入口下加 `<basePath>`），通过短期 `ui_ticket`（HMAC 绑定 user+plugin+version+host_id+5 分钟过期）校验，访问时复核用户 active/`plugins:read`、插件 enabled/version、仅允许 `ui/**`/`assets/**`；严格 CSP（`frame-ancestors 'self'`、`connect-src 'none'` 等）、HTML `no-store`、静态 ETag/304；iframe `sandbox="allow-scripts"`（无 `allow-same-origin`/`allow-top-navigation`/`allow-forms`，opaque origin）；父页面校验 `event.source === iframe.contentWindow`、`pluginId`、`requestId` 唯一与消息 ≤64KiB（不依赖 opaque origin 的 `event.origin`）；桥消息可携带 `host_id`；所有 RPC 经 server 权限/插件授权/主机范围校验；不暴露 Cookie/父页面 DOM/本地存储。
- 风险表述：同进程 wasmtime 依赖其隔离性；server 本身为非特权用户，逃逸不直接获 root；仍可读元数据库/主密钥（§7）。M7+ 评估独立插件宿主进程。

### 3.7 依赖与供应链

- 提交 `Cargo.lock` / `web/pnpm-lock.yaml`；CI 运行 `cargo deny`（许可证/漏洞/来源）、`cargo audit`、`pnpm audit` 按严重级门禁；Dependabot 每周更新。
- 依赖新增需说明用途；避免未维护 crate；`unsafe` 默认禁止，确需时集中封装/注释/评审；禁用不必要 native TLS（优先 rustls）。
- 发布产物提供 SHA256SUMS，GPG 签名按 secrets 可选（未配置时如实说明）；打包脚本固定工具版本；Agent-only 包/升级包必须签名校验（M7+）。
- 插件/应用源仅信任内置/管理员显式配置源；远程源强制 HTTPS + 哈希/签名（应用外部源 v0.2）。

### 3.8 安全默认配置

| 项 | 默认值 |
|----|--------|
| Server 监听 | `127.0.0.1:7080`（不默认暴露 `0.0.0.0`） |
| Agent 本地监听 | 仅 UDS `/run/rspanel/agent.sock`（0660 root:rspanel，目录 0750 tmpfiles），不监听任何入站 TCP |
| Agent Gateway | 默认 `enabled=false`；启用时 mTLS TLS 1.3 监听 7443，仅受管网段可达，CA 私钥 root 0600，默认人工审批注册 |
| 首次初始化 | 必须本机 setup token；24h 过期；一次性；未初始化时安全等待 |
| 会话 Cookie | HttpOnly + SameSite=Strict；HTTPS 下 Secure；2h 空闲/24h 绝对超时 |
| API Token | 仅显示一次；哈希存储；默认只读 scopes；`host_scope` 默认 all（受用户主机范围约束） |
| 配置权限 | `server.toml` root:rspanel 0640（含密码 0600）；`agent.toml` root:root 0600 |
| 日志级别 | `info`；debug 不默认开启 |
| 文件写入 | 原子写、保留权限；解压清除 setuid/setgid |
| 防火墙/SSH 变更 | 二次确认 + 校验 + 快照/自动回滚（SSH 事务持久化） |
| 插件 | 默认无权限；未签名需显式确认（配置信任根后强制验签） |
| 多机权限 | 单控制面信任根；主机范围 RBAC/Token/插件范围（M7/M8）；高危操作按主机确认 |

### 3.9 应用商店仓库源与模板供应链

| 威胁 | 控制 |
|------|------|
| 恶意仓库内脚本/hook/二进制 | 模板只承载声明式 manifest/Compose 模板/说明/图标；manifest 严格白名单拒绝脚本/hook；Git 拉取禁用系统/全局配置、hooks、submodule 与 `file://`/SSH/`git://`/`ext::` 协议 |
| 仓库内容路径穿越/符号链接/超限/索引炸弹 | 仅 HTTPS Git 仓库 + 固定 commit 快照；相对路径白名单、拒绝 symlink/submodule/重复路径；文件数/单文件/模板版本/仓库快照大小上限与超时；同步失败清理临时目录并保留旧快照 |
| 签名伪造/源替换/中间人 | 官方源固定 Ed25519 公钥指纹（支持轮换列表）验签 `index.json` 原始字节；自定义源 `pinned_key` 或 TOFU（首次同步后待管理员确认指纹才激活），`allow_unsigned` 仅显式开启且持续显示未签名警告；索引内所有文件 SHA-256 逐个校验 |
| 模板/Compose 逃逸或注入 | 仅 `{{ var }}` 占位符，无表达式/循环/任意代码；YAML 安全转义后重新解析校验；拒绝 `build`/`privileged`/危险 capabilities/devices/host 网络与危险宿主挂载；仅允许受管数据目录或具名卷；安装时 Agent 再独立校验 |
| Secret 泄露 | secret 变量不进入渲染后的 compose 明文，仅以 `.env`（0600）注入；Job params/日志/审计/SSE 不保存或回显明文；源私有凭据引用 `secrets` 表且 API 仅回 `has_auth` |
| 同步请求 SSRF/私有网络探测 | 默认仅 HTTPS 公网、禁止重定向跨域/到内网/链路本地/元数据地址；私网 Git 需显式配置；DNS 解析结果检查与超时/大小限制；凭据不回显错误 |
| 未授权变更应用源/安装 | `apps:read`/`apps:manage` 权限区分，源增删改/同步/信任/安装/升级均写审计；Viewer 只读；非特权 server 不直接连 Docker/宿主 |

## 4. 安全测试与验证

> 审查执行记录与修复证据见 [security-audit.md](security-audit.md)（ISSUE-023）。

- 单元/属性测试：路径规范化/逃逸、归档解压攻击、权限/主机范围匹配、Problem Details 不泄露内部细节、脱敏器、证书 SAN/吊销校验、enrollment token 生命周期、Gateway 帧边界。
- 集成测试：未认证/越权/CSRF/CORS/会话过期/限流；UDS 非 `rspanel` UID 被拒；非法方法/参数；符号链接攻击；插件超时/超内存/未授权 host call/主机范围越权；iframe 桥伪造；SSH 回滚事务在 `kill -9` Agent 后恢复；`reconciling`/fencing 对账。
- 系统/E2E（容器/VM）：sshd 回滚窗口、Nginx 配置失败回滚、防火墙应用失败恢复、setup token 防抢注；多机注册/审批/证书轮换/吊销/滚动升级/跨主机越权测试（M7+）。
- 发布前：依赖审计、默认配置审查、密钥/凭据不落仓库扫描、OpenAPI 敏感字段检查、文档/脚本门禁。

## 5. 已知边界与不在范围

1. **root 主机被攻陷**：不防御内核/root 级恶意软件；本地/远程 Agent 以 root 运行，宿主被 root 控制时无法保证面板安全。
2. **server 用户权限下的数据与远程信任根**：主密钥、元数据库与 Gateway CA 配置（经隔离 helper 访问时除外）与 server 同机；若 server 进程/非特权用户被完全控制，攻击者可读取其可访问数据、调用本地 Agent 白名单能力，且在多机启用时可能影响已注册远程主机（§3.3 明确接受并缓解）。更强的 CA/密钥隔离、外部 KMS/HSM、多控制面 HA 属后续增强。
3. **HTTPS 终止**：默认不内置面向公网的 TLS；部署者负责反代/证书/受信代理配置（`trusted_proxies`/`public_url`），否则 Secure Cookie/来源 IP 不准确。
4. **多租户隔离**：v0.1 面向单主机管理团队；主机范围 RBAC/Token/插件范围在 M7/M8 实现，不提供跨租户网络/磁盘级隔离。
5. **物理/主机本地攻击**：拥有 `rspanel` 用户或 root 权限的本机攻击者不在防护范围；CA 私钥/主密钥文件权限是最后一道边界。
6. **插件市场信任**：无公共插件市场；管理员自行评估来源与签名信任根；插件同进程运行依赖 wasmtime 隔离。
7. **外网服务/模板风险**：Webhook/HTTP 插件/SMTP/ACME 目标校验是 SSRF 基础防护，不替代出站网络隔离；应用外部源 v0.2 才提供签名仓库支持。
