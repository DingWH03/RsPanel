# 常见问题、排障与已知限制

> 状态：v0.1.0 实现基线（未发布）。M1–M5 核心垂直切片已实现并在 Debian 12 arm64 本地验证；文中标注为规划或后续的能力（TOTP、API Token、ACME、数据库纳管、Compose Stack、告警发送、WASM 插件、多机）当前尚未启用，详见 [roadmap.md](../../roadmap.md)。

## 1. 常见问题

**支持哪些 Linux 系统？**
Debian/Ubuntu（deb/apt）、Fedora/RHEL 系（rpm/dnf）、Arch Linux（pacman），架构 x86_64 与 arm64，依赖 systemd。v0.1 不支持其他发行版或非 systemd 环境。

**需要 root 吗？**
安装软件包与生成 setup token 需要 sudo/root。Web 服务本身以非特权用户 `rspanel` 运行；独立的 `rspanel-agent` 以 root 运行，仅通过本地 Unix Socket 执行经过校验的能力。

**面板元数据可以使用已有的 PostgreSQL/MySQL 吗？**
可以。在 `/etc/rspanel/server.toml` 配置 `[database].url`，并确保用户有迁移权限（或预先单独执行迁移）。v0.1 不提供后端间自动数据迁移。

**密钥存在哪里？丢失会怎样？**
凭据使用主密钥 `/var/lib/rspanel/server/master.key` 加密后存入元数据库。请同时备份两者；主密钥丢失后，已加密凭据（数据库密码、TLS 私钥、TOTP secret、通知密钥）将无法解密。

**可以管理多台主机吗？**
v0.1 不可以，单面板只管理本机（`local`）。远程 Agent 与主机切换的设计见 [multi-host.md](../../multi-host.md)（ADR-0013），计划在 v0.2（多机基础）与 v0.3（主机组、主机范围 RBAC/插件、多机监控告警）提供。远程 Agent 不监听入站 TCP：它主动以 mTLS 出站连接控制面 Agent Gateway（7443）。

**为什么其他机器访问不了面板？**
服务默认只监听 `127.0.0.1:7080`。请通过 HTTPS 反向代理访问，或在确认防火墙与 HTTPS 后显式修改监听地址（不推荐直接暴露明文端口）。参见 [configuration.md](configuration.md) 与 [docs/deployment.md](../../deployment.md)。

**修改 SSH 配置怎么避免把自己锁在外面？**
SSH 变更会应用校验通过的受管配置片段，并在 Agent 侧启动 60 秒确认窗口；若超时未在面板确认或重载失败，Agent 会自动恢复旧配置。修改 SSH 端口时请先在防火墙放行新端口。

**卸载应用后容器数据会删除吗？**
卸载仅停止 Compose stack 并保留数据卷/数据目录；删除数据需要显式确认。自动备份计划在 v0.2 提供。

**安装 RsPanel 本身需要 Docker 吗？**
不需要。面板以原生 systemd 服务运行；Docker 仅用于容器与应用商店功能，安装是可选的。

**为什么审计日志里看不到普通只读查询？**
审计记录安全相关与变更操作以及敏感读取（凭据揭示、终端开始/结束、敏感下载）；普通只读列表通常不记录，以控制日志量与性能。

## 2. 排障

### 页面无法访问 / 反向代理 502

1. `systemctl status rspanel-server`
2. 检查监听：`ss -lntp | grep 7080`（应为 `127.0.0.1:7080`）。
3. 检查反向代理上游地址/端口是否为 `http://127.0.0.1:7080`。
4. 查看 `journalctl -u rspanel-server -n 100 --no-pager`。

### API 返回 `503 host_offline` / `agent_unavailable`

该错误只影响目标主机（响应中含 `host_id`）；`/readyz` 与其他主机保持正常。

1. `systemctl status rspanel-agent`
2. 检查运行时目录与 socket：`ls -ld /run/rspanel`（应为 `drwxr-x--- root rspanel`）、`ls -l /run/rspanel/agent.sock`（应为 `srw-rw---- root rspanel`）。`/run/rspanel` 由 tmpfiles 创建；若属主变成 `root:root`，执行 `sudo systemd-tmpfiles --create /usr/lib/tmpfiles.d/rspanel.conf`。
3. 执行 `sudo rspanel-ctl doctor` 获取诊断信息。
4. 查看 `journalctl -u rspanel-agent -n 100 --no-pager`，确认 server 以 `rspanel` 用户运行且 `agent.toml` 的 `allowed_uid` 匹配。多机（M7+）还需检查 Gateway 7443 可达性/NTP/证书状态与主机的 `last_seen_at`。

### 经反向代理后登录立即失效 / CSRF 失败

- 确认代理传递 `Host` 与 `X-Forwarded-Proto`。
- 在 `server.toml` 配置 `public_url` 与 `trusted_proxies`，仅信任代理地址。
- 使用与 `public_url` 一致的协议/域名访问（HTTPS）；检查 `cookie_secure` 设置。

### 修改配置后服务启动失败

- 启动时拒绝未知字段：检查 `server.toml`/`agent.toml` 是否有拼写错误或不支持的键。
- 查看 `journalctl -u rspanel-server -n 100` 中的配置、数据库连接或迁移错误。
- 确认 `/var/lib/rspanel/server` 属主为 `rspanel:rspanel` 且可写，数据库文件权限正确。

### 站点部署任务失败

在 **任务中心**（`/jobs`）中查看对应 Job 日志，常见原因：

- `nginx -t` 校验失败：旧配置保持不变，修正域名/上游/选项后重新应用。
- 主 Nginx/OpenResty 配置未包含受管 include 目录：按面板提示添加（该修改同样走校验与备份）。
- 端口/域名冲突：应用前会被拒绝，请调整站点或已有配置。

### SSH 变更提示确认但连接不上

确认窗口超时后 Agent 会自动回滚；待确认事务已持久化，即使 Agent 崩溃/被重启或控制面不可达，恢复后仍会执行回滚。请等待窗口结束，用旧配置重连，并在确认防火墙已放行新 SSH 端口后再试。若已完全无法远程登录，请使用服务商控制台/带外方式登录主机，删除 `/etc/ssh/sshd_config.d/99-rspanel.conf`（或恢复备份）后重载 sshd。

### 插件失败或超时

- 查看插件页面的状态/错误信息与 server 日志。
- 确认插件 ABI 与面板版本兼容、所需权限已授权。
- 插件有内存与执行时间限制；仅在信任插件且主机资源充足时调整设置。

### 磁盘占用不断增长

- 在设置或 `server.toml` 中调低保留天数（审计、任务日志、指标）。
- 检查任务日志/审计日志量与容器日志（宿主机应配置 Docker 日志轮转）。
- 按需备份并清理 `/var/lib/rspanel/agent/` 下的旧站点/安全备份（保留 `operations/` 与 `pending/` 恢复状态，它们有大小/数量上限）。

## 3. 已知限制（v0.1）

- v0.1 仅支持单机管理；多机扩展（出站 mTLS Agent Gateway、主机注册/证书、`host_id` 上下文、主机范围 RBAC/插件、Job 对账、滚动升级）的设计见 [multi-host.md](../../multi-host.md)，计划在 v0.2/v0.3 实现。
- 仅支持单个 server 实例（无高可用/多写）。
- 暂无计划任务与自动备份/恢复（计划 v0.2）；此前请使用外部工具备份。
- v0.1 不含 PHP 运行环境管理、DNS-01 ACME、WAF、SSH 公钥管理。
- 插件能力有意受限（不可直接访问文件系统/网络，不可执行终端或任意宿主命令）；插件 ABI 为 v1，后续可能演进。
- 元数据库切换后端不自动迁移数据。
- 不支持非 systemd Linux、Windows 与 macOS 主机。
- 用户手册维护中英双语；其他语言后续提供。

## 4. 获取帮助与报告安全问题

- 使用问题/缺陷：通过 GitHub Issues 提交，附复现步骤、环境（发行版/架构/版本/数据库后端）、期望与实际行为、脱敏后的日志。
- 安全漏洞：**不要**公开提 Issue，请通过 GitHub Security Advisories 私下报告。详见 [SECURITY.md](../../../SECURITY.md)。
