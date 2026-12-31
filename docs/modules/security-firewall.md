# 防火墙与安全模块（security-firewall）

> 实现状态（v0.1.0 未发布）：已实现 UFW/firewalld 状态与统一规则、快照/apply/启停回滚；SSH 白名单受管片段、`sshd -t` 校验、持久化待确认事务与 Agent 本地回滚定时器（含启动恢复）；fail2ban 状态/受管 jail/解封/组件 Job 安装；7 项基线检查与修复建议、权限/审计/SSE 与前端页面。SSH 公钥、基线自动修复与更多后端列入 v0.2+。

## 1. 职责与边界

- 管理宿主防火墙：支持 UFW（Debian/Ubuntu 常见）与 firewalld（Fedora/RHEL 系常见），并规划 nftables 后端；查看规则、增删改规则、启用/禁用防火墙、应用变更（带快照与失败回滚）。
- SSH 加固：管理受控 `sshd_config.d` 片段（端口、PasswordAuthentication、PermitRootLogin、PubkeyAuthentication、MaxAuthTries 等白名单项），校验、延迟确认窗口与自动回滚；展示当前有效配置摘要（`sshd -T`）。
- fail2ban：安装/服务状态、jail 列表与状态、启用/禁用/参数查看（v0.1 基础）。
- 安全基线检查：只读检查项（防火墙启用、SSH 配置风险、root 登录、密码认证、自动更新状态、监听端口等）并给出建议。
- **不负责**：WAF、入侵检测（除 fail2ban）、系统漏洞扫描、SELinux/AppArmor 策略管理（后续）、用户账号管理（宿主系统用户不在 v0.1 面板范围，面板用户归 users-rbac）。
- **主机作用域**：防火墙/SSH/fail2ban/基线检查均以目标 `host_id` 执行（v0.1 `local`）；API 通过 `host_id` 参数/路径指定（安全状态类接口使用 `/hosts/{host_id}/security/...` 或 query `host_id` 统一约定），权限需覆盖目标主机范围；审计/事件携带 `host_id`。

## 2. 防火墙抽象与能力探测

- `FirewallBackend` trait 实现：`UfwBackend`、`FirewalldBackend`；探测顺序/规则：若已启用/已安装 UFW 使用 UFW；若 firewalld 活跃使用 firewalld；若两者均无则返回 `not_supported` 并提示可安装/启用（v0.1 不自动安装防火墙，避免改变用户网络状态；安装引导可显式触发）。
- 规则模型（统一抽象）：
  - 基础入站策略（默认拒绝/允许/拒绝）与出站策略（v0.1 以默认拒绝入站 + 显式放行常用端口呈现；不直接暴露任意 iptables 规则）。
  - 规则：`{ id/位置, action: allow|deny|reject?, protocol: tcp|udp|any, port_or_range, source?: cidr/any, interface?, comment? }`；端口校验 1..=65535 或范围；CIDR 校验（IPv4/IPv6）。
  - 系统关键规则保护：SSH 当前端口提示不可误删/删除前警告；面板管理端口若经反代只需本机，可不暴露。
- 查询：后端原始规则转换为统一模型（含顺序）供 UI 展示；同时返回后端类型、状态、默认策略、原始摘要。
- 应用（`security.firewall.apply`）：
  1. 接收完整期望规则集合/变更（增删改 + 默认策略），校验；
  2. 快照当前规则（后端导出/备份文件到 `/var/lib/rspanel/agent/security/backups/firewall/<ts>/`）；
  3. 应用（UFW 逐条 `ufw --force ...` 参数数组；firewalld 用 `firewall-cmd --permanent` + `--reload`）；批量失败时恢复快照并重新加载；
  4. 验证实际规则与期望一致（读回对比）；失败回滚并返回 `apply_failed_rolled_back`；
  5. 风险确认：删除/禁用可能断开管理的规则时 server 侧要求显式确认并提示；启用防火墙在未放行 SSH 端口时给出强提示（可在 UI 自动建议加入当前 SSH 端口规则）。
- 禁用/启停防火墙：需二次确认；快照与回滚；审计。

## 3. SSH 加固设计

- **当前状态**：`sshd -T` 输出解析生效配置（端口、permitrootlogin、passwordauthentication、pubkeyauthentication、maxauthtries、allowtcpforwarding 等白名单键）+ 主配置文件监听端口（注意 `sshd -T` 偶有权限/依赖问题，回退解析 `sshd -T -C` 或配置文件）。
- **修改流程**：
  1. Server 校验白名单键/值（`port` 1..=65535、避免与其他已知端口冲突提示；认证类为 yes/no 枚举；不允许未知选项）→ Job；
  2. Agent 先确保 `/etc/ssh/sshd_config.d/` 存在并在主配置中包含 `Include /etc/ssh/sshd_config.d/*.conf`（若未包含，先按安全模式添加 Include：备份主配置 → 校验 `sshd -t` → reload；Ubuntu/Debian/Arch 默认已包含；RHEL 系路径可能为 `/etc/ssh/sshd_config.d/` 且已包含，按探测处理）；
  3. 写入受管片段 `/etc/ssh/sshd_config.d/99-rspanel.conf`（临时文件 + 原子替换；权限 0644/0600 按 sshd 要求）；
  4. `sshd -t` 校验；失败回滚片段并返回 `config_validation_failed`；
  5. `sshd -t` 校验通过后，**先持久化待确认事务**（旧配置备份/新配置哈希/截止时间/确认 token 哈希/operation_id）再 Reload/重启 sshd（按发行版使用 `sshd`/`ssh` 服务单元，优先 `reload` 或 `systemctl try-reload-or-restart`，校验服务支持）；
  6. **确认窗口**：服务端记录变更（返回 `confirm_token`/截止时间，默认 60 秒）；Agent 在应用前将待确认事务原子写入 `/var/lib/rspanel/agent/pending/<operation_id>.json`（root 0600：旧配置备份、新配置哈希、截止时间、确认 token 哈希、host_id/operation_id），随后启动本地回滚定时器。窗口内用户通过 Web 点击“我已确认连接正常”（`security.ssh.confirm`，校验一次性 token 哈希 + 当前配置哈希）取消回滚；若超时未确认或 reload 后连接探测失败，则自动恢复旧片段、reload、记录回滚结果并告警/事件。
  7. 变更端口时：UI 必须提示先在防火墙放行新端口（可一键加入待应用规则），避免锁死；顺序建议为“先放行新端口，再改 sshd，再确认”。
- **安全注意**：SSH 是管理生命线，任何失败都不能留下无法连接的状态；确认窗口机制必须在 Agent 即使与 server 断连、崩溃或被 systemd 重启时也能触发回滚：Agent 启动时扫描 `pending/`，已过期→立即回滚，未过期→恢复定时器；确认接口校验当前配置哈希与一次性 token；server 重启/断连不影响本地回滚。
- 密钥管理（authorized_keys 编辑）不在 v0.1 范围（v0.2 评估），避免暴露高风险管理功能。

## 4. fail2ban 与安全基线

- **fail2ban**：
  - 能力探测：是否安装/服务状态/版本；通过 `rspanel-pkg` 安装（可选引导 Job）；管理：`security.fail2ban.status`（服务、jail 列表、当前封禁 IP 摘要）、`security.fail2ban.jail_set`（启用/禁用 jail、基础参数如 maxretry/bantime/findtime 白名单校验，写入 `/etc/fail2ban/jail.d/99-rspanel.local` 并 reload）、`security.fail2ban.unban`（解封 IP，校验 IP 格式）。
  - v0.1 不提供任意 jail 配置编辑器；不支持/未安装时明确提示。
- **安全基线检查**（只读优先，返回检查项列表）：
  - 防火墙是否启用且默认入站策略；
  - SSH：root 登录方式、密码认证、端口、MaxAuthTries、是否允许空密码（`PermitEmptyPasswords`）；
  - fail2ban 是否安装/运行；
  - 面板自身：是否仅监听回环/是否 HTTPS（由 server 侧配置检查，不由 Agent 检查）、默认管理员密码风险（不可检测明文，仅检查 setup 完成与 2FA 状态由 server 提供）；
  - 系统更新：包管理器可升级包数量/最近更新时间（只读查询，须限制超时与输出；不自动升级）；
  - 监听端口/服务摘要（可选）；磁盘加密/swap 等低优先级项后续增加。
  - 每项返回 `{ id, title, status: pass|warn|fail|info|unknown, detail, remediation? }`；检查不做任何系统修改，耗时操作走 Job/缓存。v0.1 基线检查可按需同步执行（读取配置/命令），超时控制。

## 5. Agent RPC 方法

| 方法 | 参数要点 | 返回/说明 |
|------|----------|-----------|
| `security.firewall.capabilities` | `{ host_id? }` | 后端类型、可用性、状态 |
| `security.firewall.capabilities` | `{ host_id? }` | 后端探测与支持列表 |
| `security.firewall.status` | `{ host_id? }` | 后端、启用状态、默认策略、统一规则列表、版本哈希与摘要 |
| `security.firewall.apply` | `{ default_inbound, rules, version? }` | 快照/应用/读回验证；失败回滚；返回新状态与快照路径 |
| `security.firewall.set_enabled` | `{ enabled: bool, confirm: bool }` | 启用/禁用（快照+校验+失败恢复） |
| `security.ssh.status` | `{}` | 生效配置摘要、受管片段内容/存在性、当前端口 |
| `security.ssh.apply` | `{ host_id, options: SshOptions }` | 持久化待确认事务并启动确认窗口，返回 `{ confirm_token, expires_at, operation_id }`；校验失败不改动 |
| `security.ssh.confirm` | `{ host_id, confirm_token }` | 校验一次性 token + 当前配置哈希，确认成功并取消回滚 |
| `security.fail2ban.status` | `{}` | 安装/服务/jail/封禁摘要 |
| `security.fail2ban.install` | `{}` | 安装引导（Job） |
| `security.fail2ban.jail_set` | `{ jail, enabled?, params? }` | 写入受管 jail 配置并 reload（备份/回滚） |
| `security.fail2ban.unban` | `{ jail, ip }` | 解封 IP |
| `security.baseline.check` | `{}`（或 `checks?`） | 检查项结果列表（只读，超时控制） |

## 6. 浏览器 API 与事件

| 方法与路径 | 权限 | 说明 |
|------------|------|------|
| `GET /api/v1/hosts/{host_id}/security/firewall` | `security:read` | 后端/状态/规则 |
| `POST /api/v1/hosts/{host_id}/security/firewall/apply` | `security:manage` | 同步校验并应用期望规则（返回新状态与快照路径；未放行 SSH 端口时要求 `confirm=true`，失败自动回滚并返回 `apply_failed_rolled_back`） |
| `POST /api/v1/hosts/{host_id}/security/firewall/enable` / `disable` | `security:manage` | 启用/禁用（要求 `confirm=true`；快照+状态读回验证，失败恢复原状态） |
| `GET /api/v1/hosts/{host_id}/security/ssh` | `security:read` | 当前 SSH 配置摘要、受管片段与待确认窗口状态 |
| `POST /api/v1/hosts/{host_id}/security/ssh/apply` | `security:manage` | 同步校验并应用 SSH 白名单选项（202，返回一次性确认 token/expires_at/operation_id；token 不写审计/SSE；审计） |
| `POST /api/v1/hosts/{host_id}/security/ssh/confirm` | `security:manage` | 校验一次性 token + 当前片段哈希并确认变更（取消自动回滚；失败返回 `confirmation_failed`） |
| `GET /api/v1/hosts/{host_id}/security/fail2ban` | `security:read` | fail2ban 状态 |
| `POST /api/v1/hosts/{host_id}/security/fail2ban/install` | `security:manage` | 通过 `components.install` Job 安装/启用 fail2ban（202 Job） |
| `PATCH /api/v1/hosts/{host_id}/security/fail2ban/jails/{jail}` | `security:manage` | 启用/禁用/参数 |
| `POST /api/v1/hosts/{host_id}/security/fail2ban/jails/{jail}/unban` | `security:manage` | 解封 IP |
| `GET /api/v1/hosts/{host_id}/security/baseline` | `security:read` | 安全基线检查结果（可带缓存时间） |

- 事件：`resources` topic（payload 含 `host_id`）：`ssh.pending_confirm`（含截止时间，不通过 SSE 传输确认令牌，需前端用接口确认）、`security.baseline_changed`（可选）。
- 审计：`security.firewall.apply/enable/disable`、`security.ssh.apply/confirm/rollback`（回滚由 Agent 触发后 server/Agent 审计记录）、`security.fail2ban.*`、`security.baseline.check`（可选）。

## 7. 安全约束

- 后端命令全部参数数组、白名单校验；禁止接受任意 iptables/nft 规则或原始 SSH 指令片段。
- 防火墙快照与回滚必须可用；变更失败不留下半应用状态。
- SSH 回滚定时器由 Agent 本地执行（不依赖 server 存活）；确认令牌一次性、有 TTL、绑定变更请求（上下文哈希）。
- 不自动安装/启用会改变网络可达性的组件，需显式用户动作；操作前提示可能断连。
- 端口/IP/接口名校验严格；输出日志脱敏（规则 IP 属配置可记录，不记录密钥/凭据）。

## 8. 异常与边界

- 无受支持防火墙后端/多个后端冲突：返回 `not_supported`/`conflict` 并说明检测结果；不擅自切换后端。
- 后端命令不可用（如 ufw 未安装）：引导安装（显式）；不返回伪成功。
- SSH 配置 Include 缺失/主配置只读/sshd 服务不存在：明确错误，不修改配置；不修改白名单之外选项。
- fail2ban 未安装/服务异常：状态展示 + 引导；jail 配置失败回滚。
- 基线检查某项命令超时/不可用：该项 `unknown` 并说明，不影响其他项。

## 9. v0.1 验收要点

- UFW 与 firewalld（至少各一种发行版环境）规则查询/增删/应用/回滚测试；模拟规则应用失败验证快照恢复。
- SSH 变更：校验失败不改动；成功变更在确认窗口内确认保持；不确认自动回滚（模拟断开）；端口修改提示与防火墙配合流程验证。
- fail2ban 安装/状态/jail/解封基础流程验证；安全基线检查项在真实发行版验证。
- 权限/二次确认/审计/参数注入（端口、IP、jail 名、注释）测试通过；SSH 回滚在 server 停止时仍生效。

## 10. 后续规划

- nftables 独立后端；SSH 公钥管理；fail2ban 更丰富配置；SSH 连接测试/当前会话管理；系统更新管理；SELinux/AppArmor 状态；安全基线自动修复（需独立权限与确认）；2FA 强制策略等安全策略中心。
