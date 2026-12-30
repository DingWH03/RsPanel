# 部署与运维参考

本文面向部署者：描述进程拓扑、文件与用户布局、配置、systemd、反向代理 HTTPS、数据库后端切换、升级/回滚、卸载与常见排障。用户操作说明见 [user-guide/zh-CN/](user-guide/zh-CN/README.md) 与 [user-guide/](user-guide/README.md)。

> 当前为文档设计基线，最终路径/命令以实现后打包内容为准；差异会通过本文与用户手册同步更新。

## 1. 部署拓扑

```mermaid
flowchart LR
    U["管理员浏览器"] -->|HTTPS 443| RP["Caddy / Nginx 反向代理"]
    RP -->|HTTP 127.0.0.1:7080| S["rspanel-server<br/>用户 rspanel"]
    S -->|UDS /run/rspanel/agent.sock| A["rspanel-agent<br/>root"]
    S --> DB[("SQLite 或 PostgreSQL / MySQL")]
    A --> H["宿主 Linux 系统"]
```

- **单机部署（v0.1）**：server 与本地 agent 在同一主机（`host_id=local`）；默认 server 只监听 `127.0.0.1:7080`。多机扩展（M7+，详见 §11 与 [multi-host.md](multi-host.md)）在控制面启用 Agent Gateway（mTLS 7443），远程 Agent 主动出站连接、不监听入站端口。
- **公网访问**：必须经反向代理启用 HTTPS（Caddy/Nginx）；不要在防火墙直接暴露 7080 明文端口；Gateway 7443 也不经普通 HTTP 反向代理暴露。
- **数据库**：默认 SQLite 文件，无需额外服务；切换 PostgreSQL/MySQL 时需提前准备数据库与账号（连接串放 `/etc/rspanel/server.toml`，权限 0640，含密码时 0600 或使用 0600 EnvironmentFile）。

## 2. 安装包与文件布局

| 路径 | 属主/权限（建议） | 说明 |
|------|-------------------|------|
| `/usr/bin/rspanel-server`、`rspanel-agent`、`rspanel-ctl` | root:root 0755 | 二进制 |
| `/etc/rspanel/server.toml` | root:rspanel 0640（含数据库密码时 0600 或使用 0600 EnvironmentFile） | server 配置（模板为 `.example`） |
| `/etc/rspanel/agent.toml` | root:root 0600 | agent 配置（root 读取，无需 rspanel 组可读） |
| `/usr/share/rspanel/web/`（若外置） | root:root 0755 | 前端静态资源（默认内嵌进 server） |
| `/var/lib/rspanel/server/` | rspanel:rspanel 0750 | 元数据库（`rspanel.db*`）、主密钥 `master.key`（0600）、插件/应用目录、setup token 文件 |
| `/var/lib/rspanel/agent/` | root:root 0750 | Agent 状态：站点备份、操作日志 `operations/`、SSH 待确认事务 `pending/`、ACME 临时、安全配置备份等（root 0600 文件） |
| `/run/rspanel/` | root:rspanel 0750 | 由 packaging tmpfiles 创建；`agent.sock`（0660 root:rspanel，Agent 创建） |
| `/etc/rspanel/gateway/`（M7+） | root:root 0700 | Gateway 服务端证书/私钥 `tls.crt\|key` 与内部 CA `ca.crt\|key`（CA key 0600 root） |
| `/etc/rspanel/certs/<id>/` | root:root 0700 | 托管 TLS 证书与私钥（`fullchain.pem`、`privkey.pem` 0600） |
| `/opt/rspanel/stacks/<stack_id>/` | root:root 0750 | Compose 应用 stack 工作目录 |
| `/var/www/rspanel-acme/` | root:root 0755 | ACME HTTP-01 挑战文件 web root（仅挑战期间含文件） |
| `/var/lib/rspanel/agent/acme/` | root:root 0700 | ACME 账户密钥 `account.key`（0600 root） |
| `/var/log/rspanel/server/` | rspanel:rspanel 0750 | `server.log`（0640，JSON 行）与 `archive/server-*.log.gz`；进程内轮转/gzip 归档（默认 20 MiB/每日，保留 30 天/512 MiB） |
| `/var/log/rspanel/agent/` | root:rspanel 0750 | `agent.log`（root 0640）与 `archive/agent-*.log.gz` |
| `/var/log/rspanel/ctl/` | root:rspanel 0750 | `ctl.log`（root 0640）与 `archive/ctl-*.log.gz`；CLI 管理操作同时写审计与 `access_events`/日志 |
| `/var/log/nginx/rspanel-<site>-*.log` | Nginx 默认属主 | 受管站点固定访问/错误日志；`/etc/logrotate.d/rspanel-nginx` 每日轮转、gzip、保留 14 份 |
| `/var/lib/docker/containers/*/*-json.log` | root:root（Docker） | 容器日志由 Docker `json-file` 管理；默认 `10m × 3`（`components.install` 首次安装 Docker 时写入，已有 `daemon.json` 保留） |
| 服务/系统日志 | journald | 两个服务默认输出到 stderr → journald；查询经 Agent `journalctl`，面板不复制原始日志入 SQL；详见 [modules/logging.md](modules/logging.md) |

- 系统用户/组 `rspanel` 由安装包创建（sysusers），不可登录、无 sudo、不属于 docker 组。
- `/run/rspanel` 由 packaging 的 tmpfiles.d（`/usr/lib/tmpfiles.d/rspanel.conf`）创建：`d /run/rspanel 0750 root rspanel -`、`d /var/lib/rspanel/server 0750 rspanel rspanel -`、`d /var/lib/rspanel/agent 0750 root root -`；不要依赖 systemd `RuntimeDirectory` 默认创建 `root:root`。
- 安装包不覆盖已有 `/etc/rspanel/*.toml`；升级时保留用户配置与数据；安装后启用并启动两个 systemd 服务（未生成 setup token 时 server 处于安全等待初始化状态）。

## 3. 配置文件

### 3.1 `/etc/rspanel/server.toml`（摘要，完整字段见 [config/server.toml.example](../config/server.toml.example) 与 [core-contracts.md](modules/core-contracts.md) §2.4）

```toml
[server]
bind = "127.0.0.1:7080"
public_url = "https://panel.example.com"
trusted_proxies = ["127.0.0.1/32"]   # 只有来自这些地址的 X-Forwarded-* 才可信

[database]
url = "sqlite:///var/lib/rspanel/server/rspanel.db"
# url = "postgres://rspanel:REPLACE_ME@127.0.0.1:5432/rspanel"
# url = "mysql://rspanel:REPLACE_ME@127.0.0.1:3306/rspanel"
max_connections = 8
run_migrations = true

[agent]
socket = "/run/rspanel/agent.sock"
request_timeout_ms = 10000

[agent_gateway]              # 多机扩展（M7+，默认关闭；完整字段见 config/server.toml.example）
enabled = false
listen = "0.0.0.0:7443"
public_url = "wss://panel.example.com:7443/agent/v1/connect"
tls_cert_file = "/etc/rspanel/gateway/tls.crt"
tls_key_file = "/etc/rspanel/gateway/tls.key"
ca_cert_file = "/etc/rspanel/gateway/ca.crt"
ca_key_file = "/etc/rspanel/gateway/ca.key"

[secrets]
master_key_file = "/var/lib/rspanel/server/master.key"

[security]
session_idle_minutes = 120
session_absolute_hours = 24
cookie_secure = "auto"     # 经 HTTPS 反代时设为 auto/always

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

### 3.2 `/etc/rspanel/agent.toml`（摘要，完整字段见 [config/agent.toml.example](../config/agent.toml.example) 与 [core-contracts.md](modules/core-contracts.md) §2.4）

```toml
[socket]
path = "/run/rspanel/agent.sock"
allowed_uid = 0             # 0=自动解析 rspanel 用户 UID；也可写显式 UID
mode = "0660"

[host]
host_id = "local"
metric_sample_interval_ms = 1000
ring_buffer_seconds = 60
heartbeat_interval_secs = 10

[remote]                     # 多机扩展（M7+，默认关闭；Agent 仅出站 mTLS，不监听入站端口）
enabled = false
gateway_url = "wss://panel.example.com:7443/agent/v1/connect"
cert_file = "/etc/rspanel/agent/host.crt"
key_file = "/etc/rspanel/agent/host.key"
ca_file = "/etc/rspanel/agent/ca.crt"

[terminal]
idle_timeout_minutes = 30
max_session_hours = 8

[files]
max_edit_bytes = 2097152
max_upload_bytes = 2147483648

[security]
ssh_confirm_window_secs = 60
```

完整字段与校验规则见 [core-contracts.md](modules/core-contracts.md) §2.4 与 `config/*.example`；未知字段会被拒绝（启动报错并写入 journald），避免拼写错误造成不安全默认。

### 3.3 环境变量覆盖

- 前缀 `RSPANEL_SERVER__` / `RSPANEL_AGENT__`，双下划线表示层级（如 `RSPANEL_SERVER__SERVER__BIND=127.0.0.1:8080`、`RSPANEL_SERVER__DATABASE__URL=...`）。
- systemd 可使用 `EnvironmentFile=-/etc/rspanel/server.env`（权限 0600）传递敏感连接串，避免写入命令行。

## 4. systemd 单元

`rspanel-agent.service`（root）：

```ini
[Unit]
Description=rspanel privileged agent
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
ExecStart=/usr/bin/rspanel-agent --config /etc/rspanel/agent.toml
Restart=on-failure
RestartSec=3
# /run/rspanel（0750 root:rspanel）由 tmpfiles.d 创建，不使用 RuntimeDirectory（默认会创建 root:root）
# 加固按宿主操作需求收敛（见文档与实现评审）：不设置会阻止管理 systemd/包管理/网络的过度沙箱
NoNewPrivileges=no
LimitNOFILE=65535

[Install]
WantedBy=multi-user.target
```

`rspanel-server.service`（非特权）：

```ini
[Unit]
Description=rspanel web server
After=network-online.target rspanel-agent.service
Wants=network-online.target rspanel-agent.service

[Service]
Type=simple
User=rspanel
Group=rspanel
ExecStart=/usr/bin/rspanel-server --config /etc/rspanel/server.toml
Restart=on-failure
RestartSec=3
UMask=0077
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectControlGroups=yes
RestrictAddressFamilies=AF_INET AF_INET6 AF_UNIX
ReadWritePaths=/var/lib/rspanel/server
# /run/rspanel 由 tmpfiles 创建为 0750 root:rspanel，server 用户可访问 agent.sock（0660 root:rspanel）
EnvironmentFile=-/etc/rspanel/server.env
LimitNOFILE=65535

[Install]
WantedBy=multi-user.target
```

- server 采用尽量严格的沙箱（只写 `ReadWritePaths`，无 root）；agent 因需管理系统，加固项以不破坏功能为前提在实现/打包阶段验证（例如 `ProtectHome=no`、保留对 `/etc`、`/var`、`/run/systemd`、Docker socket 的访问）。
- `/usr/lib/tmpfiles.d/rspanel.conf` 示例：

```text
d /run/rspanel 0750 root rspanel -
d /var/lib/rspanel 0750 root root -
d /var/lib/rspanel/server 0750 rspanel rspanel -
d /var/lib/rspanel/agent 0750 root root -
```

- 安装包 postinst 运行 `systemd-sysusers`、`systemd-tmpfiles --create rspanel.conf`，并 `systemctl enable --now rspanel-agent rspanel-server`（或 daemon-reload 后 enable/restart）。
- 依赖关系：`Wants=` 不强制失败（agent 挂掉 server 仍可启动）；启动顺序 `After=`。

## 5. 反向代理与 HTTPS

**Caddy 示例（自动 HTTPS）**：

```caddy
panel.example.com {
    reverse_proxy 127.0.0.1:7080
}
```

**Nginx 示例（SSE/WS 支持）**：

```nginx
server {
    listen 443 ssl;
    http2 on;
    server_name panel.example.com;

    ssl_certificate     /etc/letsencrypt/live/panel.example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/panel.example.com/privkey.pem;

    client_max_body_size 32m;

    location / {
        proxy_pass http://127.0.0.1:7080;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection $connection_upgrade;
    }

    # SSE 不被缓冲
    location = /api/v1/events {
        proxy_pass http://127.0.0.1:7080;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_buffering off;
        proxy_cache off;
        proxy_read_timeout 1h;
    }
}
```

- 若反代不在本机，需在 `trusted_proxies` 中配置其地址，并确保只有反代能访问 7080（防火墙/绑定 loopback）。
- 使用 `cookie_secure = "auto"/"always"` 与 `public_url` 确保 Cookie Secure 与生成链接正确；反代需传递 `Host`/`X-Forwarded-Proto`。

## 6. 数据库后端切换

- **SQLite（默认）**：无需配置；文件 `/var/lib/rspanel/server/rspanel.db`（WAL 会产生 `-wal/-shm`）；备份时用 SQLite 在线备份或停服务后复制全部文件。
- **PostgreSQL / MySQL**：在 `[database] url` 配置连接串；运行迁移（`run_migrations = true` 自动执行）；确保数据库用户拥有建表/索引/迁移权限（或由 DBA 预先执行迁移并把 `run_migrations=false`）。
- 切换后端不提供自动数据迁移工具（v0.1）：从空库开始或通过导出/导入（后续可提供迁移脚本）；切换前备份原数据与主密钥。
- 多 server 实例不支持（v0.1 及多机基础阶段单实例，启动会检测数据库锁）；多主机扩展见 [multi-host.md](multi-host.md) 与 [ADR-0013](adr/0013-multi-host-agent-gateway.md)（ADR-0002 为进程权限模型、ADR-0003 为存储后端，不涉及多节点）。

## 7. 首次初始化与日常操作

```bash
# 1) 安装包默认已 enable + start 两个服务；检查状态（如未运行则手动启动，幂等）
systemctl status rspanel-agent rspanel-server
sudo systemctl enable --now rspanel-agent rspanel-server

# 2) 生成一次性 setup token（24h 有效；输出后妥善保存）
sudo rspanel-ctl setup-token

# 3) 浏览器访问（或经反代 HTTPS 域名），输入 token 创建 SuperAdmin
# 4) 检查服务状态与诊断
systemctl status rspanel-agent rspanel-server
sudo rspanel-ctl doctor
journalctl -u rspanel-agent -u rspanel-server -f
```

- 在生成 setup token 前 server 处于安全等待初始化状态，`/api/v1/auth/setup` 必须携带有效 token；`/readyz` 仅表示控制面就绪（单个 Agent 离线不会使其 503）。
- 忘记管理员密码：`sudo rspanel-ctl reset-admin --username <name>` 生成一次性重置 token（或按命令提示设置临时密码），完成后审计记录。
- 服务重启：`sudo systemctl restart rspanel-agent rspanel-server`（升级后两者同步重启）。

## 8. 升级、回滚与卸载

- **升级**：使用发行版包管理器（`apt install ./rspanel_<new>_<arch>.deb` / `dnf upgrade` / `pacman -U`）；升级前备份 `/var/lib/rspanel/server`（含 `master.key`）、`/etc/rspanel` 与（M7+）Gateway CA 密钥；服务由脚本重启；查看迁移与 CHANGELOG 兼容说明。多机 Agent 滚动升级（排空、签名 Agent-only 包、健康检查、失败回滚）见 [multi-host.md](multi-host.md) §10。
- **回滚**：重新安装上一版本包；数据库迁移设计为向后兼容一个版本周期；若发生不兼容需按发布说明恢复备份。回滚前停止服务并保留当前日志。
- **卸载**：卸载包默认保留 `/var/lib/rspanel`、`/etc/rspanel` 与受管站点/证书/stack 数据，避免误删；彻底清理需管理员手动删除并停止/移除面板创建的 Web 服务器/数据库/容器等受管资源（卸载文档逐项说明，谨慎操作）。
- **备份要点**：`master.key` 必须单独安全备份；丢失后已加密的数据库/TLS 凭据/通知凭据无法解密。M7+ 还需将 Gateway CA 私钥/证书与元数据库分别加密离线备份（CA 泄露可导致任意主机证书被伪造）。

## 9. 排障速查

| 现象 | 排查 |
|------|------|
| 页面 502/无法连接 | `systemctl status rspanel-server`；`ss -lntp \| grep 7080`；反代地址/端口；防火墙 |
| API 返回 `503 host_offline`/`agent_unavailable`（带 `host_id`） | 仅影响目标主机，其他主机与 `/readyz` 正常；`systemctl status rspanel-agent`；`ls -ld /run/rspanel`（应 0750 root:rspanel）、`ls -l /run/rspanel/agent.sock`（应 0660 root:rspanel）；`sudo rspanel-ctl doctor`；journald 日志；M7+ 检查 Gateway 7443/证书状态/`last_seen_at` |
| 登录后立刻掉登录/CSRF 失败 | 反代是否正确传递 Host/`X-Forwarded-Proto`；`trusted_proxies`/`public_url` 配置；Cookie Secure 与访问协议一致 |
| 启动失败（配置/迁移） | `journalctl -u rspanel-server -n 100`；检查 `server.toml` 未知字段/路径权限/数据库连接；SQLite 目录可写 |
| 站点 apply 失败 | 查看对应 Job 日志与 `nginx -t` 错误摘要；确认受管 include 目录已包含在主配置；证书路径/域名匹配 |
| SSH 修改后要求确认 | 确认窗口 60 秒内检查新端口连接并点击确认；未确认或 Agent 重启/崩溃后仍会持久化恢复并自动回滚旧配置；确保防火墙已放行新端口 |
| 插件加载失败/超时 | 查看插件状态 `last_error` 与 server 日志；检查 ABI 版本/manifest/权限；资源限额是否过低 |
| 数据库磁盘满/性能下降 | 查看保留策略与清理任务日志；SQLite 大量写时检查长事务；备份并评估调低审计/日志保留天数 |

## 10. 安全加固清单

- [ ] 反代启用 HTTPS，7080 不对公网开放；`trusted_proxies` 仅包含实际反代地址。
- [ ] 防火墙放行 443（及必要的 SSH 端口），限制管理来源（可选 VPN/白名单）。
- [ ] 管理员启用 TOTP；使用独立账号与最小权限角色；API Token 设置过期时间与最小 scope。
- [ ] 主密钥文件与备份安全保管（0600，独立备份位置，不随普通备份外泄）；M7+ Gateway CA 私钥 root 0600、独立加密离线备份，Gateway 7443 仅对受管网段/VPN 开放。
- [ ] 确认 `/etc/rspanel/agent.toml` 为 `root:root 0600`、`server.toml` 为 `root:rspanel 0640`（含密码时 0600）；`/run/rspanel` 由 tmpfiles 创建为 0750 `root:rspanel`。
- [ ] 定期升级 RsPanel 与宿主机安全更新；关注 [SECURITY.md](../SECURITY.md) 与 CHANGELOG。
- [ ] 插件仅安装可信来源并复核权限（未配置信任根时对 unsigned 插件显式确认；生产建议配置 `trusted_signing_keys`）；应用模板 v0.1 仅使用内置模板。


## 11. 多机部署（M7+）

> 仅在启用多机阶段使用；v0.1 保持 `[agent_gateway].enabled=false`、远程 Agent `[remote].enabled=false`。完整设计见 [multi-host.md](multi-host.md)。

### 11.1 控制面准备

1. 准备 Gateway 服务端证书（公共 CA 或内部 CA 签发，证书 SAN 包含 Agent 访问的 Gateway 主机名）与内部 CA：`/etc/rspanel/gateway/tls.crt|key`、`/etc/rspanel/gateway/ca.crt|key`（目录 0700 root；CA 私钥 0600 root，最小权限使用/备份）。
2. 在 `/etc/rspanel/server.toml` 配置 `[agent_gateway]`：`enabled=true`、`listen="0.0.0.0:7443"`、`public_url="wss://panel.example.com:7443/agent/v1/connect"`、证书/CA 路径、`enrollment_token_ttl_minutes=10`、`heartbeat_interval_secs=10`；`auto_approve_enrollment` 默认 `false`（首次注册需管理员审批）。
3. 防火墙/安全组仅允许受管主机网段或 VPN 访问 7443/tcp；**不要**把 7443 放进普通 Caddy/Nginx HTTP 反代；确保控制面与 Agent 时间同步（NTP，时钟偏差过大时证书/token 校验失败并明确报错）。
4. 重启 `rspanel-server`；`/readyz` 检查 Gateway 配置/监听（仍不依赖任何 Agent 在线）。

### 11.2 远程主机注册

1. 管理员在面板（权限 `hosts:manage`）创建一次性 enrollment token（TTL 10 分钟，仅显示一次）。
2. 在目标主机安装 Agent-only 包（deb/rpm/pacman，仅含 `rspanel-agent` 与 systemd unit）并准备 Gateway 地址/CA：
   ```bash
   # 示例（包名以发布产物为准）
   sudo apt install ./rspanel-agent_<version>_arm64.deb
   sudo rspanel-agent enroll --gateway wss://panel.example.com:7443/agent/v1/connect \
     --ca-file /etc/rspanel/agent/ca.crt --token <一次性token>
   ```
   `enroll` 生成 root 0600 私钥与 CSR，校验服务端证书/主机名后提交注册；控制面校验 token 并创建 `hosts` 记录（`pending` 或按 `auto_approve_enrollment` 自动批准），签发绑定 `urn:rspanel:host:<host_id>` 的客户端证书与配置（写入 `agent.toml` 的 `[remote]`/`[host].host_id`）。
3. 管理员在面板批准（若为 pending）→ Agent 以 mTLS 出站连接 Gateway（`wss://.../agent/v1/connect`）→ `HELLO` 能力握手/心跳 → 主机 `online`。
4. 验证：面板主机列表出现新主机与 `last_seen_at`；`ss -lntp` 在远程主机上**不应**看到 `rspanel-agent` 监听端口（仅出站连接）；控制面 `GET /api/v1/hosts` 展示状态。

### 11.3 远程主机运维要点

- **无入站端口**：目标主机只需出站访问 Gateway 7443（HTTP 代理环境可用 `HTTPS_PROXY` `CONNECT`，仍强制 mTLS）；无需映射端口/NAT。
- **证书与生命周期**：证书默认 90 天，到期前 14 天自动轮换（旧证书在短期重叠期后失效）；吊销在 Gateway 实时生效；主机重装使用新 token 注册新 `host_id`，旧主机走退役/吊销流程。
- **备份**：控制面备份必须包含元数据库、`master.key`、`/etc/rspanel/gateway/`（CA 与 Gateway 证书/私钥）；Agent 端 `operations/`、`pending/` 为恢复用临时状态，崩溃后自动恢复/对账。
- **滚动升级**：升级 Server 后再逐台升级 Agent（`hosts.agent_upgrade` Job 排空→校验签名 Agent-only 包→重启→`HELLO`/能力复核→失败回滚），避免机群同时重启。
- **容量与监控**：M7 初值 ≥100 台在线主机（[multi-host.md](multi-host.md) §11）；监控 `GET /api/v1/hosts` 在线状态与 Gateway 连接数/限流日志，单主机离线只影响该主机操作与告警。
- **安全**：单控制面是机群信任根；限制 `hosts:manage` 与全局角色的授予，按主机组分配最小权限，启用审计并定期备份 CA/主密钥。
