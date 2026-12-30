# 配置参考

> 状态：v0.1.0 实现基线（未发布）。M1–M5 核心垂直切片已实现并在 Debian 12 arm64 本地验证；文中标注为规划或后续的能力（ACME、完整数据库纳管、WASM 插件、多机）当前尚未启用，详见 [roadmap.md](../../roadmap.md)。

## 1. 配置文件

| 文件 | 属主/权限（建议） | 用途 |
|------|-------------------|------|
| `/etc/rspanel/server.toml` | `root:rspanel` 0640（含数据库密码时 0600） | Web 服务、元数据库、安全/保留策略、插件限制、`[agent_gateway]`（多机 M7+） |
| `/etc/rspanel/agent.toml` | `root:root` 0600 | Unix Socket、host_id、采样、终端/文件/SSH 限制、`[remote]`（多机 M7+） |

下方配置为节选；完整字段模板以 [`config/server.toml.example`](../../../config/server.toml.example) 与 [`config/agent.toml.example`](../../../config/agent.toml.example) 为准（未知字段启动时拒绝）。

环境变量覆盖前缀为 `RSPANEL_SERVER__` 与 `RSPANEL_AGENT__`，双下划线表示层级（如 `RSPANEL_SERVER__SERVER__BIND=127.0.0.1:8080`）。敏感环境变量可放入权限为 0600 的 `EnvironmentFile`。

## 2. 服务端常用配置

```toml
[server]
bind = "127.0.0.1:7080"              # 默认仅监听本机
public_url = "https://panel.example.com"
trusted_proxies = ["127.0.0.1/32"]    # 仅信任这些地址的 X-Forwarded-*

[database]
url = "sqlite:///var/lib/rspanel/server/rspanel.db"
# url = "postgres://rspanel:REPLACE_ME@127.0.0.1:5432/rspanel"
# url = "mysql://rspanel:REPLACE_ME@127.0.0.1:3306/rspanel"
run_migrations = true

[security]
session_idle_minutes = 120
session_absolute_hours = 24
cookie_secure = "auto"                # auto | always | never

[retention]
audit_days = 180
job_days = 30
job_log_days = 14
metric_1m_days = 7
metric_5m_days = 30

[plugin]
enabled = true
max_memory_mb = 64
max_execution_ms = 5000
```

- **元数据库**：默认 SQLite，无需额外服务；将 `database.url` 改为 PostgreSQL 16+ 或 MySQL 8+ 连接串即可切换，数据库用户需有建表/迁移权限（或预执行迁移并设 `run_migrations = false`）。v0.1 不提供后端间自动数据迁移。
- **主密钥**：`/var/lib/rspanel/server/master.key`（32 字节，0600，属主 `rspanel`）。请独立备份并妥善保管；丢失后已加密的凭据（数据库密码、TLS 私钥、通知通道密钥、TOTP secret）无法解密。
- **反向代理**：经 Caddy/Nginx 访问时配置 `public_url` 与 `trusted_proxies`，并确保代理传递 `Host`、`X-Forwarded-Proto`、WebSocket 升级头，且对 `/api/v1/events`（SSE）禁用缓冲。示例见 [docs/deployment.md](../../deployment.md)。
- **Cookie 安全**：HTTPS 下使用 `cookie_secure = "auto"` 或 `"always"`，确保会话 Cookie 带 `Secure`。

## 3. Agent 配置

```toml
[socket]
path = "/run/rspanel/agent.sock"
allowed_uid = 0          # 0=自动解析 rspanel 系统用户 UID；也可显式指定 UID
mode = "0660"

[host]
metric_sample_interval_ms = 1000

[terminal]
idle_timeout_minutes = 30
max_session_hours = 8

[files]
max_edit_bytes = 2097152
max_upload_bytes = 2147483648

[sites]
cert_dir = "/etc/rspanel/certs"
acme_root = "/var/www/rspanel-acme"        # HTTP-01 挑战根目录（0755）
acme_account_key = "/var/lib/rspanel/agent/acme/account.key" # 0600 root
acme_allow_local = false                   # 仅测试使用

[stacks]
root = "/opt/rspanel/stacks"  # 受管 Compose Stack 根目录（.env 0600、compose.yaml、meta.json）

[security]
ssh_confirm_window_secs = 60
```

- Agent 只监听本地 Unix Socket，不监听任何入站 TCP 端口。多机（v0.2+，见 [multi-host.md](../../multi-host.md)）增加可选出站 mTLS 连接 Agent Gateway（`[remote]`），默认关闭。
- `host_id = "local"` 表示本机；远程主机在注册时由控制面分配 UUIDv7（M7+）。
- `allowed_uid` 应解析为 `rspanel` 服务用户；Agent 还会通过 `SO_PEERCRED` 校验对端身份。
- 文件编辑/上传限制与终端超时由 Agent 强制执行，可按运维需要与主机容量调整。

## 4. 界面内设置

部分选项可在 **设置** 页面调整：站点名称、保留策略、默认通知设置、插件全局限制与部分安全展示选项。敏感值（SMTP 密码、Webhook secret、数据库凭据）在界面中只写不读：加密存储，仅返回 `has_password`/掩码状态。

## 5. 端口与网络

| 服务 | 默认 | 暴露方式 |
|------|------|----------|
| Web/API（rspanel-server） | `127.0.0.1:7080` | 仅回环；经 HTTPS 反向代理对外 |
| Agent | Unix Socket `/run/rspanel/agent.sock` | 仅本机；目录 0750 `root:rspanel`，socket 0660 |
| 受管服务 | 按模块（如 Nginx 80/443、MySQL 3306、PostgreSQL 5432、Redis 6379） | 由你决定；受防火墙规则控制 |

## 6. 备份与恢复

- 备份 `/var/lib/rspanel/server`（含 WAL 文件的元数据库、`master.key`、插件/应用目录数据）与 `/etc/rspanel`。
- 建议将 `master.key` 与数据库备份分开存放在安全位置。
- SQLite 请使用在线备份机制，或停服务后连同 `-wal`/`-shm` 一起复制。
- 面板/数据库/站点自动备份计划在 v0.2 提供；此前请使用你自己的备份工具。
- 多机配置（M7+）：`server.toml` 的 `[agent_gateway]`（默认 `enabled=false`，mTLS 7443）与 `agent.toml` 的 `[remote]` 字段见 [multi-host.md](../../multi-host.md) 与 [deployment.md](../../deployment.md) §11；控制面备份还需包含 Gateway CA 密钥/证书。
