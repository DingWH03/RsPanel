# 用户、RBAC 与会话模块（users-rbac）

> 实现状态（v0.1.0 未发布）：已实现 setup token、登录/登出/会话/CSRF、Argon2id、内置/自定义角色权限、用户管理与 reset-admin、`logs:read`/`logs:manage`、API Token（默认只读 scopes/Bearer/撤销）、登录限速与账户锁定、密码修改/个人资料/会话管理；TOTP+恢复码已实现（密钥 XChaCha20-Poly1305 加密、防重放、恢复码一次性、登录校验）；剩余 OIDC/Passkey/登录通知等后续能力。

## 1. 职责与边界

- 首次初始化（setup token 校验、创建 SuperAdmin）、登录/登出、TOTP 二次验证、密码管理、会话列表与撤销。
- 用户管理（创建/编辑/禁用/重置密码/分配角色）；角色与权限管理（内置角色 + 自定义角色）。
- API Token 管理（用户自助创建/撤销/查看；管理员可管理全部或按权限）。
- 登录限速与安全事件。
- **不负责**：宿主 Linux 系统账号（`/etc/passwd` 等，v0.1 不管理）、SSO/OIDC/LDAP（后续）、细粒度资源级 ACL（v0.1 仅模块级权限 + 主机范围；资源归属按自身数据规则）。

## 2. 权限模型

### 2.1 权限字符串

权限格式 `resource:action`，集中定义于 `rspanel-core::permissions`：

| 资源 | 权限 |
|------|------|
| 主机登记 | `hosts:read`, `hosts:manage`（多机注册/审批/禁用/退役/升级；v0.1 仅 `hosts:read` 查看 `local`，`hosts:manage` 保留给 Multi-host） |
| 单主机监控/服务 | `host:read`, `host:manage` |
| 终端 | `terminal:use` |
| 文件 | `files:read`, `files:write` |
| 站点/证书 | `sites:read`, `sites:manage` |
| 数据库 | `databases:read`, `databases:manage` |
| 容器 | `containers:read`, `containers:manage` |
| 应用商店 | `apps:read`, `apps:manage` |
| 安全 | `security:read`, `security:manage` |
| 用户/角色 | `users:read`, `users:manage` |
| 审计 | `audit:read` |
| 告警 | `alerts:read`, `alerts:manage` |
| 插件 | `plugins:read`, `plugins:manage` |
| 设置 | `settings:read`, `settings:manage` |
| 凭据揭示 | `secrets:reveal` |
| 日志（已实现） | `logs:read`, `logs:manage`（查看/下载日志与归档；清理归档/日志保留） |
| 调度（v0.2） | `scheduler:read`, `scheduler:manage` |
| 备份（v0.2） | `backups:read`, `backups:manage` |
| 通配 | `*`（仅内置 `super_admin` 使用） |

### 2.2 内置角色（不可删除、权限不可修改）

| 角色 | 权限 |
|------|------|
| `super_admin` | `*` |
| `operator` | `hosts:read`、`host:read/manage`、`terminal:use`、`files:read/write`、`sites:read/manage`、`databases:read/manage`、`containers:read/manage`、`apps:read/manage`、`security:read/manage`、`audit:read`、`alerts:read/manage`、`plugins:read`、`settings:read`、`secrets:reveal`、`logs:read/manage`（N1）、`scheduler:read/manage`、`backups:read/manage`（v0.2）；**不含** `users:manage`、`hosts:manage`、`plugins:manage`、`settings:manage` |
| `viewer` | 所有已实现资源的只读权限：`hosts:read`、`host:read`、`files:read`、`sites:read`、`databases:read`、`containers:read`、`apps:read`、`security:read`、`users:read`、`audit:read`、`alerts:read`、`plugins:read`、`settings:read`、`logs:read`（N1）以及 v0.2 `scheduler:read`/`backups:read`；**不含** `terminal:use`、`secrets:reveal` 及任何 `manage` 权限 |

- 自定义角色：管理员从权限全集勾选创建；`*` 仅保留给内置 `super_admin`，不可授予自定义角色。修改/删除角色时检查是否有用户/主机范围绑定正在使用（被绑定则返回 `409 conflict`，需先迁移绑定）。
- 权限校验：`has_permission(permissions, required)` 支持精确匹配与 `*`；**有效权限 = 角色权限并集（按主机范围过滤） ∩ API Token scopes ∩ Token host_scope**。
- **主机范围绑定（多机 M7/M8，v0.1 全部 global）**：`user_roles` 即角色绑定，包含 `(user_id, role_id, scope_type, scope_id)`；`scope_type=global` 覆盖全部主机（含未来新增），`host_group`/`host` 仅覆盖对应主机/主机组。同一用户可有多条绑定取并集；`super_admin` 必须至少有一条启用状态的 `global` 绑定。API 通过 `PATCH /api/v1/users/{id}` 的 `role_bindings: [{role_id, scope_type, scope_id}]` 管理；主机组管理接口在 M8 提供（`GET/POST /host-groups`、成员管理）。

### 2.3 约束

- 至少保留一个启用状态且具有 `global scope` 的 `super_admin` 用户；不能删除/禁用/降级最后一个全局 super_admin，也不能移除自己最后一个全局 super_admin 绑定。
- 用户被禁用或角色/密码变更时：撤销相关会话（禁用/改密撤销全部会话；角色/主机范围变更使权限缓存失效，v0.1 每请求加载或短 TTL 缓存版本号）。

## 3. 首次初始化与登录

- **setup token**：`rspanel-ctl setup-token` 由本机 root/管理员生成（写入 `/var/lib/rspanel/server/setup-token.json`（0600 `rspanel`）并在元数据库记录哈希/过期时间；token 明文仅输出一次）。`POST /api/v1/auth/setup` 校验：系统尚无用户、token 有效未过期未用、用户名/密码符合规则 → 事务创建 `super_admin` 用户 + 使用标记 + 审计；初始化后删除 token 文件。重复/已初始化返回 `409 already_initialized`。
- **密码策略**：最短 10 字符（可配置），拒绝纯常见弱密码（内置最小弱口令列表或 zxcvbn 简化评分）、用户名包含/重复字符限制；修改密码需验证旧密码（非首次）；Argon2id 参数按 OWASP 推荐（m=19MiB, t=2, p=1 或更高，可配置），哈希存储 PHC 字符串。
- **登录**：`POST /api/v1/auth/login { username, password, totp? }`；失败统一 `401 invalid_credentials`；限速见详细设计；成功创建 `sessions` 行 + 设置 Cookie + 返回用户/权限/CSRF 信息；启用 TOTP 但未提供/错误返回 `401 totp_required`/`401 invalid_totp`（不创建会话）。
- **TOTP**：
  - `POST /api/v1/auth/totp/setup`（需已登录 + 密码确认）生成 secret（加密存 `secrets`，暂未启用）+ otpauth URL（前端生成二维码）；
  - `POST /api/v1/auth/totp/enable { code }` 校验后启用并生成恢复码（一次性明文返回，哈希入库）；
  - `POST /api/v1/auth/totp/disable { password, code }` 需密码 + 动态码；
  - 登录时恢复码可替代 TOTP 并消耗。
- **会话**：空闲 2h/绝对 24h（配置）；`GET /api/v1/auth/sessions` 列出当前用户会话（设备/IP/最后活跃/当前标记）；`DELETE /api/v1/auth/sessions/{id}` 撤销（其他会话需密码确认可选）；`POST /api/v1/auth/logout` 撤销当前；`POST /api/v1/auth/logout-all` 撤销全部。
- **CSRF**：`GET /api/v1/auth/csrf` 返回与会话绑定的 token（需认证；无常驻缓存）。
- **密码修改**：`POST /api/v1/auth/password { current_password, new_password }`；成功后撤销其他会话（保留当前）并审计。

## 4. 用户与角色管理 API

| 方法与路径 | 权限 | 说明 |
|------------|------|------|
| `GET /api/v1/users` | `users:read` | 列表（分页/搜索；不返回密码哈希/密文） |
| `POST /api/v1/users` | `users:manage` | 创建用户（`username, display_name?, email?, password, role_bindings`；v0.1 `role_bindings` 仅允许 `scope_type=global`） |
| `GET /api/v1/users/{id}` | `users:read` | 详情 |
| `PATCH /api/v1/users/{id}` | `users:manage` | 更新显示名/邮箱/状态/`role_bindings`（危险变更校验最后一个全局 super_admin 与主机范围） |
| `DELETE /api/v1/users/{id}` | `users:manage` | 删除用户（确认字段；最后 super_admin 保护；审计） |
| `POST /api/v1/users/{id}/reset-password` | `users:manage` | 管理员重置（生成一次性密码或指定；撤销该用户会话；审计） |
| `POST /api/v1/users/{id}/revoke-sessions` | `users:manage` | 强制登出 |
| `GET /api/v1/roles` / `POST /api/v1/roles` / `PATCH /api/v1/roles/{id}` / `DELETE /api/v1/roles/{id}` | `users:read` / `users:manage` | 角色管理（内置角色不可修改权限/删除） |
| `GET /api/v1/roles/permissions` | `users:read` | 权限全集与中文/英文展示 key（供角色编辑 UI） |
| `GET /api/v1/tokens`（自） / `POST /api/v1/tokens` / `DELETE /api/v1/tokens/{id}`（自） | 已登录 | 当前用户 API Token 管理；创建时仅返回一次明文 |
| `GET /api/v1/users/{id}/tokens` / `DELETE /api/v1/tokens/{id}`（管理员） | `users:read` / `users:manage` | 管理任意用户 Token（不含明文） |
| `GET/PATCH /api/v1/auth/profile` | 已登录 | 修改自身显示名/邮箱等（不涉及权限） |

- 其他模块引用用户时返回 `{ id, username, display_name }` 摘要，不暴露邮箱（除非权限/模块需要）。
- 用户列表/详情包含角色、状态、TOTP 启用状态、最近登录时间、创建时间；不返回密码/token 哈希/恢复码哈希。

## 5. API Token 细节

- 创建请求：`{ name, scopes?: string[], host_scope?: {"type":"all"} | {"type":"hosts","ids":[...]} | {"type":"groups","ids":[...]}, expires_at?: RFC3339 }`。**默认值固定**：`scopes` 省略时为创建者权限中的只读集合（所有 `*:read` 类权限，不含 `terminal:use`、`secrets:reveal`、任何 `manage`）；`host_scope` 省略时为 `all`（仍受创建者主机范围限制）。`scopes` 必须是权限全集子集且不能超出创建者权限；主机范围不能超出创建者的主机绑定范围。
- 返回：`{ id, name, scopes, host_scope, expires_at, token: "rsp_<id>_<secret>" }`（token 明文仅此一次）；数据库存 `token_hash = sha256(secret)`。
- 使用：`Authorization: Bearer ...`；校验哈希、未撤销/未过期/用户启用；有效权限按上述交集与主机范围计算；更新 `last_used_at`（节流）；审计动作记录 `actor_type=api_token` 与 token id 前缀。
- 撤销即时生效（每请求查库或缓存版本失效）。

## 6. 安全与审计

- 所有认证/授权失败不泄露用户存在性（登录统一错误）；登录限速按用户名+IP 与 IP 双桶（见详细设计 §2）。
- 会话/Token 哈希使用 SHA-256（随机 256-bit 熵足够，无需慢哈希）；密码/TOTP secret 使用慢哈希/加密。
- 审计动作：`auth.setup`、`auth.login.success/failure`、`auth.logout`、`auth.password_changed`、`auth.totp_enabled/disabled`、`users.create/update/delete/reset_password/revoke_sessions`、`roles.create/update/delete`、`tokens.create/revoke`、`hosts.enroll/approve/disable/enable/retire/agent_upgrade`（M7+；审计含 `host_id`）。
- 安全边界：单控制面是机群信任根（[multi-host.md](../multi-host.md) §6）；RBAC 主机范围/Token host_scope/插件范围用于限制爆炸半径；高风险管理操作（终端、SSH/防火墙、主机退役/升级、凭据揭示）按主机校验与审计。
- 修改自身关键信息（关闭 TOTP、改密码、撤销会话）需要密码/动态码确认；管理员重置密码强制生成随机密码并建议用户首次登录修改（v0.1 在界面提示）。
- 权限列表变更需同步 [security-model.md](../security-model.md) 与测试；前端按权限隐藏/禁用导航与操作，但不作为安全边界。

## 7. 验收要点（v0.1）

- 首次初始化：无 token/过期/重复使用/弱密码均失败；成功后 setup 接口关闭；`rspanel-ctl reset-admin` 可用。
- 登录/登出/会话过期/撤销/限速/TOTP（含恢复码与重放保护）测试通过。
- RBAC：每种角色的允许/拒绝矩阵测试；最后全局 super_admin 保护；内置角色不可修改；Token scope/主机范围交集、默认只读 scopes、撤销/过期测试。
- 多机（M7/M8）：角色绑定 `global/host_group/host` 并集、Token/插件主机范围越权测试、主机组管理接口与审计。
- 安全测试：头部注入、错误信息不泄露用户存在性、密码哈希参数与常量时间校验、审计事件完整。

## 8. 后续

- OIDC/SSO、WebAuthn/Passkey、更细粒度资源级权限（按站点/数据库/容器分组授权）、登录通知、会话设备管理与可疑登录提示、密码过期策略。
