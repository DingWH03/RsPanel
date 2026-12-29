# 用户、权限与安全

> 状态：v0.1.0 实现基线（未发布）。M1–M5 核心垂直切片已实现并在 Debian 12 arm64 本地验证；文中标注为规划或后续的能力（TOTP、API Token、ACME、数据库纳管、Compose Stack、告警发送、WASM 插件、多机）当前尚未启用，详见 [roadmap.md](../../roadmap.md)。

## 1. 角色与权限

RsPanel 采用基于角色的访问控制（RBAC），权限格式为 `resource:action`。

### 内置角色

| 角色 | 说明 |
|------|------|
| `super_admin` | 全部权限（`*`），包括用户、角色、插件、系统设置与凭据揭示。系统必须至少保留一个启用的 SuperAdmin。 |
| `operator` | 日常运维：主机监控/服务、终端、文件、站点/证书、数据库、容器、应用、防火墙/SSH/fail2ban/安全基线、告警、审计查看、插件查看与凭据揭示。不能管理用户/角色/插件安装与权限/全局设置。 |
| `viewer` | 各模块数据与审计只读；无终端、无凭据揭示、无变更权限。 |

内置角色不可删除、权限不可修改。SuperAdmin 可从权限目录创建自定义角色以获得更窄或不同的权限集合。

### 权限目录（v0.1）

`hosts:read`、`hosts:manage`（主机注册/生命周期，v0.2+；v0.1 仅 `hosts:read` 查看 `local`）、`host:read`、`host:manage`、`terminal:use`、`files:read`、`files:write`、`sites:read`、`sites:manage`、`databases:read`、`databases:manage`、`containers:read`、`containers:manage`、`apps:read`、`apps:manage`、`security:read`、`security:manage`、`users:read`、`users:manage`、`audit:read`、`alerts:read`、`alerts:manage`、`plugins:read`、`plugins:manage`、`settings:read`、`settings:manage`、`secrets:reveal`。v0.2 预留：`scheduler:read/manage`、`backups:read/manage`。

### 重要说明

- 所有 API、WebSocket、SSE 主题与文件下载都在服务端强制校验权限；前端隐藏按钮只是体验优化。
- `secrets:reveal` 可查看/复制明文凭据（如数据库密码），每次揭示都会写审计，请谨慎授予。
- `operator` 权限较强（经 Agent 具备 root 级操作能力），应视为日常运维管理员角色；需要更细限制时请使用自定义角色。
- 多机主机范围（v0.2/v0.3，见 [multi-host.md](../../multi-host.md)）：角色可绑定 `global`、主机组或单台主机；Token 与插件 `capability:<id>@<scope>` 权限携带相同主机范围。服务端按目标 `host_id` 校验有效权限交集；v0.1 仅使用全局/`local`。

## 2. 账号安全

- 密码使用 Argon2id 哈希存储；策略要求至少 10 个字符并拒绝常见弱密码。
- **TOTP 两步验证**：在个人设置中开启（需密码确认）；请保存开启时显示的一次性恢复码，每个恢复码仅可使用一次。
- 会话：默认空闲超时 2 小时、绝对超时 24 小时；可查看并撤销自己的会话；禁用用户或修改密码会撤销相关会话。
- 登录请求有频率限制；连续失败会触发退避/临时锁定。

## 3. API Token

可在个人设置中为脚本/CI 创建 Token：

- 明文只在创建时显示一次（`rsp_<id>_<secret>`），服务端仅保存哈希。
- 需要选择 scope（你的权限子集；省略时默认只读集合 `*:read`，不授予写/终端/凭据揭示权限）、可选主机范围（v0.1 为 `all`；多机 M7+ 可限制到主机/主机组）、可选过期时间与名称。Token 明文仅创建时显示一次；实际有效权限为“用户权限 ∩ Token scope ∩ 主机范围”。
- Token 不能用于交互登录，调用时使用 `Authorization: Bearer <token>`；撤销立即生效，并记录最后使用时间。
- 请妥善保管 Token，不要粘贴到共享日志或 Issue 中。

## 4. 安全默认值与硬性规则

- Web 服务默认监听 `127.0.0.1:7080` 并以非特权用户 `rspanel` 运行；特权操作由 root 身份的 `rspanel-agent` 经本地 Unix Socket 执行，并进行严格能力校验。
- 首次初始化必须使用在主机上通过 `sudo rspanel-ctl setup-token` 生成的一次性 token。
- 会话 Cookie 为 `HttpOnly`、`SameSite=Strict`；Cookie 认证的变更请求需要 CSRF token。生产环境应经反向代理启用 HTTPS。
- 危险操作（删除数据、SSH/防火墙变更、卸载应用并删除数据、揭示凭据）需要显式确认并记录审计。
- 敏感信息（TLS 私钥、数据库密码、SMTP/Webhook 密钥、TOTP secret）使用信封加密存储，日志中不明文输出。
- 插件运行在非特权 server 进程的 WASM 沙箱中，默认无任何权限；能力调用与高风险操作不可用，除非明确授权且受支持。

## 5. 管理员恢复

- 忘记 SuperAdmin 密码：在主机上执行 `sudo rspanel-ctl reset-admin --username <name>` 生成一次性重置 token（或按命令提示操作）。该操作仅限本机并写入审计。
- 丢失 TOTP 设备：使用恢复码；若恢复码也已用完，有主机权限的管理员可使用 CLI 恢复流程。启用 2FA 前请先规划恢复码的保存。
