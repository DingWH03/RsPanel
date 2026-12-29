# ADR-0010: 认证、会话、API Token 与 RBAC 模型

- 状态：Accepted
- 日期：2026-12-29
- 相关文档/代码：[modules/users-rbac.md](../modules/users-rbac.md)、[security-model.md](../security-model.md)、[detailed-design.md](../detailed-design.md) §2

## 背景

面板拥有宿主 root 操作能力，认证与授权是核心安全边界。需要同时支持浏览器交互与自动化集成，支持首台主机的安全初始化，防止 CSRF/XSS/暴力破解/会话劫持，并提供可理解的权限模型（管理员、运维、只读与自定义角色）。

## 决策

- **首次初始化**：必须由本机管理员执行 `rspanel-ctl setup-token` 生成一次性高熵 token（存哈希与过期时间，24 小时有效，文件 0600）；`POST /api/v1/auth/setup` 校验后创建唯一初始 SuperAdmin 并永久关闭 setup；`reset-admin` 仅本机 root/sudo 可用。
- **认证方式**：
  - 浏览器会话：登录（用户名 + 密码 + 可选 TOTP）创建随机会话 token（≥256 bit），数据库仅存哈希；使用 Cookie `rspanel_session`：`HttpOnly`、`SameSite=Strict`、`Path=/`、按配置 `Secure`；空闲 2h / 绝对 24h 超时；变更密码/禁用/角色重大变更撤销相关会话。
  - API Token：`Authorization: Bearer rsp_<token_id>_<secret>`；仅创建时明文返回，DB 存 secret 哈希与元数据（scope、过期、撤销、last_used）；权限 = 用户权限 ∩ token scopes。
- **CSRF**：Cookie 认证的非安全方法必须携带 `X-Rspanel-CSRF`（与会话绑定，可通过 `GET /auth/csrf` 获取）并校验同源 `Origin`/`Referer`；Bearer Token 请求无需 CSRF。
- **密码与 TOTP**：密码 Argon2id（PHC 字符串、强度策略、统一错误避免用户枚举）；登录按用户名+IP 与 IP 限速/退避；TOTP RFC 6238（secret 信封加密存储，时间步防重放，一次性恢复码哈希存储）。
- **RBAC**：权限字符串 `resource:action` 集中定义（如 `hosts:read/manage`、`host:read/manage`、`terminal:use`、`sites:manage`、`secrets:reveal`、`users:manage`）；内置角色 `super_admin`（`*`）、`operator`、`viewer` 不可删除/权限不可改；自定义角色可选权限子集。**主机范围**（ADR-0013）：角色绑定/Token/插件授权支持 `global`/`host_group`/`host` 范围（v0.1 全部 global/`local`），有效权限为角色（按主机范围）∩ Token scopes ∩ Token host_scope ∩ 插件授权。路由级权限声明默认拒绝 + 服务层资源/状态/主机范围校验；后端强制，前端隐藏仅体验优化；至少保留一个具有 global 绑定的启用 SuperAdmin。
- **API Token 默认**：`scopes` 省略时默认为创建者权限中的只读集合（`*:read`，不授予写/终端/凭据揭示）；`host_scope` 省略时为 `all`（仍受创建者主机范围限制）；secret 仅创建时返回一次。
- **敏感揭示**：查看明文凭据需要 `secrets:reveal` + 显式接口 + 主机范围 + 审计；默认 DTO 只返回 `has_*`/掩码。

## 后果

### 正面

- 浏览器交互防 CSRF/XSS 窃取（HttpOnly Cookie），自动化使用独立可撤销 Token；权限模型简单清晰，易于文档化与测试。
- 首次初始化不可被远程抢注；应急恢复有明确本机通道。
- 密码/TOTP 存储与日志脱敏符合安全基线。

### 代价/风险

- Cookie 认证在同源 SPA 下需管理 CSRF token（前端封装 SDK）；跨域/多域名部署受限（v0.1 同源设计）。
- API Token 权限交集与 scope 配置增加 UI/理解成本；TOTP 恢复码/重置流程需用户教育。
- 模块级 RBAC 不支持资源级细粒度权限（v0.1）；多团队隔离受限。

### 缓解

- 统一 `AuthContext` 提取器/中间件与前端 API 客户端自动附加 CSRF；Route 权限声明与测试矩阵；文档提供角色模板与最小权限建议。
- 明确 `trusted_proxies`/`public_url`/Cookie Secure 配置与部署示例。
- 资源级权限/SSO/Passkey 列入后续路线图。

## 备选方案

| 方案 | 放弃原因 |
|------|----------|
| 仅 Bearer Token 认证（localStorage 存 token） | XSS 可直接窃取长期凭据；浏览器体验与 CSRF 防护不自然 |
| 无状态 JWT（不支持撤销） | 会话撤销/权限变更即时生效困难；无法记录会话设备 |
| 首次访问网页直接创建管理员（无本地 token） | 远程抢注风险高（尤其监听配置错误时） |
| 复用系统 Linux 账号/PAM 认证 | 依赖宿主配置、权限映射复杂；面板用户与系统用户职责不同 |

## 验证

- 自动测试/检查：setup token 全流程与重放/过期测试；登录限速/统一错误；CSRF/Origin 校验；会话超时/撤销；TOTP/恢复码；角色权限矩阵与最后 SuperAdmin 保护；Token scope/过期/撤销。
- 手工/跨平台待验证项：HTTPS 反代下 Cookie Secure/CSRF 行为；主流浏览器会话/登出体验。
