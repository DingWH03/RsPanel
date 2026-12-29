# rspanel 安全模型

本文定义 rspanel 的资产、信任边界、威胁假设、安全控制与已知边界。安全相关默认值与实现约束必须与本文一致；安全策略变化需要新增 ADR 并同步 [security-model.md](security-model.md)、[protocols.md](protocols.md) 与测试。

## 1. 资产

| 资产 | 说明 | 影响 |
|------|------|------|
| 宿主系统控制权 | root 权限操作（服务、包、配置、防火墙、容器、数据库） | 最高：完全失陷 |
| 面板管理员凭据 | 密码、TOTP secret、会话 Cookie、CSRF token、API Token | 高：可进一步操作宿主 |
| 托管凭据 | 数据库管理员口令、TLS 私钥、ACME 账户密钥、通知渠道凭据、应用变量 | 高：横向影响被托管服务 |
| 元数据库 | 用户、角色、设置、审计、站点/数据库/应用登记 | 高：完整性与机密性 |
| 审计日志 | 操作记录与责任追踪 | 中高：完整性与不可抵赖 |
| 插件代码与数据 | 第三方扩展、授权与 KV | 中高：沙箱逃逸/权限滥用 |
| 面板可用性 | Web 服务与 Agent 守护进程 | 中：拒绝服务影响运维 |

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
        API["API / 会话 / RBAC / CSRF"]
        PLUG["WASM 插件沙箱"]
        STORE["仓储 / 密钥信封"]
        DB[("元数据库")]
    end
    subgraph UDS["边界 3：Unix Socket（root:rspanel 0660）"]
        SOCK["/run/rspanel/agent.sock<br/>SO_PEERCRED 校验"]
    end
    subgraph Agent["边界 4：rspanel-agent（root）"]
        RPC["能力白名单 / 参数校验"]
        MOD["受控系统模块<br/>pkg / sites / db / container / security / fs / terminal"]
    end
    HOST["边界 5：宿主系统"]

    B -->|HTTPS| RP --> API
    API --> STORE --> DB
    API --> PLUG
    API -->|JSON-RPC / SSE / WS| SOCK --> RPC --> MOD --> HOST
```

**信任假设**

1. 安装了 rspanel 的主机操作系统本身（内核、systemd、包管理器、root 账号）是可信基础；root 被攻陷不在本模型保护范围内。
2. 部署者负责反向代理 TLS 与主机防火墙；默认配置只监听 `127.0.0.1:7080`，面向不可信网络必须启用 HTTPS。
3. `rspanel-server` 进程与 `rspanel` 用户被攻陷是**需要考虑**的威胁（尤其是插件沙箱逃逸或依赖漏洞）：攻击者不应因此直接获得 root；但可读取该用户可访问的元数据库与主密钥（见 §8 已知边界）。
4. `rspanel-agent` 只信任来自 `rspanel` 用户经 UDS 的请求并进行本地安全校验，但不重新执行用户级权限判断（RBAC 在 server 完成）；server 被攻陷时攻击者可调用 Agent 能力（受方法/参数白名单限制）。
5. 插件代码不可信；必须按沙箱与最小权限处理。
6. 浏览器环境不可信（XSS 可能来自恶意内容或依赖）；会话凭据采用 HttpOnly Cookie，避免脚本直接读取。

## 3. 威胁与控制

### 3.1 身份认证与会话

| 威胁 | 控制 |
|------|------|
| 弱口令/爆破 | 密码强度策略（最短 10 位，禁止常见弱口令列表可在实现中引入）；登录按用户名+IP 与 IP 双维度限速/退避；默认不返回“用户不存在”差异 |
| 凭据泄露 | 密码 Argon2id（随机盐、合理 m/t/p 参数）；登录/改密响应与日志不包含口令；TOTP secret 加密存储 |
| 会话劫持 | 随机会话 token（≥256 bit），DB 仅存哈希；Cookie `HttpOnly`、`SameSite=Strict`、HTTPS 下 `Secure`；空闲/绝对超时；支持撤销全部会话 |
| CSRF | `SameSite=Strict` + 变更请求 `X-Rspanel-CSRF` 校验 + 同源 `Origin/Referer` 校验；Bearer Token 无 Cookie 不要求 CSRF |
| XSS | React 默认转义；禁止未净化 `dangerouslySetInnerHTML`；CSP 限制脚本源；插件 UI 在沙箱 iframe（无 `allow-same-origin`）并限制 `postMessage` 源与消息校验 |
| 点击劫持 | `X-Frame-Options: DENY`（插件预览隔离路由除外）+ CSP `frame-ancestors 'none'` |
| 开放重定向/缓存泄露 | API `Cache-Control: no-store`；不使用未校验的用户跳转地址 |
| 首次初始化被抢注 | 必须有本机 root 生成的 setup token；无有效 token 不可创建首个用户；初始化后接口永久关闭 |
| API Token 泄露 | 只显示一次；仅存哈希；按 scope 与用户权限交集；可设过期时间、撤销、最后使用时间；审计记录 token id 前缀 |

### 3.2 授权（RBAC）与审计

- 所有 `/api/v1` 路由（除健康检查与认证入口）必须显式声明权限；默认拒绝（新增路由未声明权限无法访问）。
- 权限判断在 server 集中执行：路由级权限 + 服务层资源/状态校验（如目标存在、危险操作确认参数、不允许删除最后一个 SuperAdmin）。
- 中间件/服务层即使前端隐藏按钮也必须独立校验；WebSocket/SSE/文件下载等非 REST 入口同样校验权限与资源归属。
- 审计覆盖：登录/登出/失败、用户与角色/Token 变更、终端会话开始/结束、文件写/删除/权限修改/敏感下载、站点/数据库/容器/应用/防火墙/SSH 变更、插件安装/授权/能力调用、设置/密钥操作。审计详情脱敏，禁止记录明文凭据。
- 审计为追加写；只读接口与导出需要 `audit:read`；保留策略可配置。

### 3.3 Server ↔ Agent 边界

| 威胁 | 控制 |
|------|------|
| 本地其他用户伪装成 server | UDS 目录 `0750 root:rspanel`、socket `0660 root:rspanel`；Agent 接受连接后用 `SO_PEERCRED` 校验对端 UID == `rspanel`（配置项可显式指定）；不使用 TCP 监听 |
| 恶意/被攻陷 server 调用任意命令 | Agent 不提供通用 shell/exec 能力；方法为显式能力白名单；参数结构化校验（枚举、路径、长度、正则白名单）；外部命令使用参数数组（禁止 shell 拼接），文件名/参数以 `--` 隔离 |
| 路径穿越/符号链接逃逸 | 文件与站点/数据库模块统一使用 `rspanel-fs` 的安全路径解析（逐段 `openat2`/`cap-std` 或 `O_NOFOLLOW` 校验）；受管配置路径固定前缀；拒绝受管外写入（除明确允许的文件管理根） |
| 命令/模板注入 | 不接受 shell 片段；配置模板变量经 schema 校验并转义（Nginx 片段禁止换行/注入指令）；应用模板同步校验变量与 compose 结构 |
| 响应伪造/协议错配 | 强类型 JSON-RPC schema 校验；请求/响应大小上限；协议版本握手；未知字段拒绝或忽略按 schema 约定 |
| 重放/并发冲突 | 变更请求携带期望版本/ETag；Agent 对冲突返回 `operation_conflict`；不依赖时间戳授权 |
| DoS/资源耗尽 | 请求体/响应/并发连接上限；流式接口背压与限速；子进程超时与 kill；Job 并发限额 |

### 3.4 宿主系统操作安全

- **受管资源边界**：站点配置只写受管 include 目录与受管证书目录；数据库管理只操作登记实例；容器只操作 Docker 引擎与受管 stack 目录；防火墙只通过受支持后端修改。
- **变更安全模式**：统一 “校验 → 备份 → 应用 → 健康检查 → 失败回滚”（见 [detailed-design.md](detailed-design.md) §6）。sshd 变更有延迟确认与自动回滚；防火墙变更保存快照并提示断连风险。
- **SSH 加固**：仅通过受控配置片段修改关键项（端口、PasswordAuthentication、PermitRootLogin 等白名单）；`sshd -t` 通过才应用；不直接暴露任意 sshd 配置编辑。
- **进程/服务**：systemd 单元名/动作白名单（start/stop/restart/reload/enable/disable），不接受任意 `systemctl` 参数；进程结束需要 PID 校验与二次确认；禁止通过参数注入 systemctl 选项。
- **包管理**：仅允许安装/移除受支持仓库中的包名（校验包名字符集），不执行任意仓库脚本；apt/dnf/pacman 命令使用非交互参数与环境变量（`DEBIAN_FRONTEND=noninteractive`）。
- **数据库操作**：不通过命令行参数明文传递密码；使用受保护临时配置/stdin/环境变量；生成的临时文件 0600 并在完成后清理；删除/清空操作要求二次确认。
- **容器**：Compose 文件校验结构/镜像/挂载路径（提示或禁止危险挂载如任意 `/`、`docker.sock` 默认禁止除非显式高级确认）；exec/终端受权限控制与超时；不自动信任外部模板脚本。
- **终端**：需要 `terminal:use`；审计会话开始/结束；空闲/最长时长限制；会话输出有界缓冲；默认不记录输入内容。
- **文件**：上传大小限制、临时目录 0700、归档条目/大小/压缩比限制（zip bomb）、解压拒绝绝对路径与 `..`、保留权限时清除 setuid/setgid；下载响应头清洗防 header 注入。
- **Web 站点/ACME**：ACME 采用 HTTP-01（v0.1）并正确配置挑战路径；外部域名/上游校验格式；禁止上游指向面板自身控制端口造成 SSRF 复用（仅代理用户配置目标，不代理任意内部管理接口）。

### 3.5 敏感数据与密钥管理

- **主密钥**：`/var/lib/rspanel/server/master.key`，32 字节 CSPRNG，权限 0600 owner `rspanel`；初始化时生成；支持通过配置指向外部文件/环境变量（Docker/K8s secret 场景）；可备份但不在 UI 显示。
- **信封加密**：每条秘密独立随机 24 字节 nonce，XChaCha20-Poly1305 加密，AAD 绑定 `secret:<id>:<kind>`（防密文替换/跨记录复用）；存储 `key_version` 支持轮换（新写入用新版本，后台重加密旧记录；保留旧版本密钥直到完成）。
- **主密钥丢失**：数据库中的秘密无法解密；界面与日志提示需从备份恢复主密钥，不尝试绕过。
- **凭据展示**：DTO 只返回 `has_password`/掩码/`secret_id` 引用；查看/复制明文需要额外权限（`secrets:reveal` 或模块级授权）、短时一次性接口与审计；默认不允许列表批量返回。
- **日志/审计脱敏**：统一字段级脱敏器（键名匹配 + 模块显式标注）；禁止在 URL query 中传递敏感值；错误响应不回显内部 SQL/路径/栈。
- **备份**：数据库备份/导出中的密文字段仍受主密钥保护；导出审计/配置时默认脱敏。

### 3.6 WASM 插件安全

- 运行时：`wasmtime` Component Model；禁用 WASI 文件系统/网络/环境变量；仅暴露受控 host imports（见 [protocols.md](protocols.md) §5）。
- 权限：manifest 声明权限，安装/升级时由管理员显式授权；默认不授予任何权限；运行期每次 host call 校验授权；高风险能力（终端、文件写、执行任意命令）不开放给插件（v0.1）；插件需要宿主能力时只允许 manifest 声明的 capability 白名单并经 server RBAC/审计代理。
- 资源限制：每次调用燃料/epoch 超时（默认 5s，可配置）、内存上限（默认 64 MiB）、响应大小上限、KV 配额；超限终止并返回 `plugin_timeout`/`plugin_resource_limit`，必要时自动禁用插件并告警。
- 代码完整性：插件包（`.rspanel-plugin`）包含 manifest、WASM 组件、静态 UI；安装校验 SHA-256、签名（如启用信任根）与 ABI 版本；包解压防路径穿越与大小上限。
- UI 隔离：插件页面运行在 `sandbox="allow-scripts"` iframe（不授予 `allow-same-origin`），通过 `postMessage` 桥调用受限 API；桥校验消息来源、请求 ID 与权限，不暴露 cookie/父页面 DOM。
- 风险表述：同进程 WASM 依赖 wasmtime 隔离；若未来引入需要更强隔离的插件，可迁移至独立进程/独立用户；该演进路径已在架构中预留。

### 3.7 依赖与供应链

- 提交 `Cargo.lock` / `pnpm-lock.yaml`；CI 运行 `cargo deny`（许可证/漏洞/来源）、`cargo audit`（或等价工具）、前端 `pnpm audit` 按严重级门禁。
- 依赖新增需说明用途；避免重复/未维护 crate；禁用不安全默认 feature（如不必要的 openssl/native-tls 可由 rustls 替代）。
- 发布产物附带校验和（后续配置签名）；打包脚本固定工具版本。
- 插件/应用模板源默认只信任内置与管理员显式配置的源；远程索引校验 HTTPS + 签名/哈希。

### 3.8 安全默认配置

| 项 | 默认值 |
|----|--------|
| Server 监听 | `127.0.0.1:7080`（不默认暴露 `0.0.0.0`） |
| Agent 监听 | 仅 UDS `/run/rspanel/agent.sock`，0660 root:rspanel |
| 首次初始化 | 必须本机 setup token；24 小时过期；一次性 |
| 会话 Cookie | HttpOnly + SameSite=Strict；TLS 启用时 Secure；2h 空闲/24h 绝对超时 |
| 日志级别 | `info`；debug 不默认开启（防止敏感信息） |
| 文件写入 | 原子写、保留权限、清除 setuid/setgid（解压） |
| 防火墙/SSH 变更 | 二次确认 + 校验 + 自动回滚/确认窗口 |
| 插件 | 默认无权限；未签名需管理员显式确认（可配置仅允许签名） |
| 审计保留 | 180 天；安全事件不可删除单条 |

## 4. 安全测试与验证

- 单元/属性测试：路径规范化与逃逸用例、归档解压攻击、权限字符串匹配、Problem Details 不泄露内部细节、脱敏器。
- 集成测试：未认证/越权/CSRF/CORS/会话过期/限流；Agent UDS 非 `rspanel` UID 被拒；非法方法/参数被拒；符号链接攻击；插件超时/超内存/未授权 host call。
- 端到端安全测试（容器/VM）：sshd 回滚窗口、Nginx 配置失败回滚、防火墙应用失败恢复、setup token 防抢注。
- 发布前：依赖审计、默认配置审查、密钥/凭据不落仓库扫描、OpenAPI 中敏感字段检查。

## 5. 已知边界与不在范围

1. **root 主机被攻陷**：本模型不防御内核/root 级恶意软件；Agent 以 root 运行，宿主已被 root 控制时无法保证面板安全。
2. **server 用户权限下的数据**：主密钥与元数据库由 `rspanel` 用户可读；若 server 进程被完全控制，攻击者可读取面板管理的密文并解密（以及调用 Agent 白名单能力）。因此插件沙箱与依赖安全尤为关键；可选的更强隔离（Agent 保存主密钥/独立插件进程）属于后续增强范围。
3. **HTTPS 终止**：默认不内置面向公网的 TLS；部署者需正确配置反向代理、证书与受信代理头（`trusted_proxies`），否则 Secure Cookie/来源 IP 可能不准确。
4. **多租户隔离**：v0.1 面向单主机管理团队，不提供跨租户数据隔离。
5. **物理/主机本地攻击**：拥有本机 `rspanel` 用户或 root 权限的攻击者不在防范围。
6. **插件市场信任**：v0.1 没有公共插件市场；管理员需自行评估插件来源与签名信任根。
