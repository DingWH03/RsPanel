# Configuration Reference

> **Document status: v0.1.0 implementation baseline (unreleased).** The core M1–M5 vertical slice is implemented and verified locally on Debian 12 arm64. Items marked as planned or future (ACME, full database management, WASM plugins, multi-host) are not active yet; see [roadmap.md](../roadmap.md).

## 1. Configuration files

| File | Owner / mode (recommended) | Purpose |
|------|----------------------------|---------|
| `/etc/rspanel/server.toml` | `root:rspanel` 0640 (0600 if it contains a database URL with password) | Web server, metadata database, security/retention/plugin settings, `[agent_gateway]` (multi-host, M7+) |
| `/etc/rspanel/agent.toml` | `root:root` 0600 | Unix socket, host_id, sampling, terminal/file/SSH limits, `[remote]` (multi-host, M7+) |

The snippets below are excerpts; the complete canonical templates live in [`config/server.toml.example`](../../config/server.toml.example) and [`config/agent.toml.example`](../../config/agent.toml.example) and are the source of truth for all fields (unknown keys are rejected at startup).

Environment overrides use prefixes `RSPANEL_SERVER__` and `RSPANEL_AGENT__` with `__` for nesting (for example `RSPANEL_SERVER__SERVER__BIND=127.0.0.1:8080`). Sensitive environment values can be placed in an `EnvironmentFile` with mode 0600.

## 2. Common server settings

```toml
[server]
bind = "127.0.0.1:7080"              # default: loopback only
public_url = "https://panel.example.com"
trusted_proxies = ["127.0.0.1/32"]    # only trust X-Forwarded-* from these addresses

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

- **Metadata database**: SQLite is the default and needs no extra service. PostgreSQL 16+ and MySQL 8+ are supported by changing `database.url`; the database user needs permission to create/migrate tables (or run migrations separately with `run_migrations = false`). Switching backends does not provide automatic data migration in v0.1.
- **Secrets master key**: `/var/lib/rspanel/server/master.key` (32 bytes, mode 0600, owner `rspanel`). Back it up separately and securely; if it is lost, encrypted credentials (database passwords, TLS keys, notification secrets, TOTP secrets) cannot be recovered.
- **Reverse proxy**: configure `public_url` and `trusted_proxies` when running behind Caddy/Nginx. Ensure the proxy passes `Host`, `X-Forwarded-Proto`, WebSocket upgrade headers, and disables buffering for `/api/v1/events` (SSE). See [../deployment.md](../deployment.md).
- **Cookie security**: with HTTPS, `cookie_secure = "auto"` or `"always"` ensures session cookies carry `Secure`.

## 3. Agent settings

```toml
[socket]
path = "/run/rspanel/agent.sock"
allowed_uid = 0          # 0 = auto-detect the rspanel system user; or set an explicit UID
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
acme_root = "/var/www/rspanel-acme"        # HTTP-01 challenge web root (0755)
acme_account_key = "/var/lib/rspanel/agent/acme/account.key" # 0600 root
acme_allow_local = false                   # tests only

[stacks]
root = "/opt/rspanel/stacks"  # managed Compose stack root (0600 .env, compose.yaml, meta.json)

[security]
ssh_confirm_window_secs = 60
```

- The agent only listens on the local Unix socket; it never opens any inbound TCP port. Multi-host (v0.2+, see [multi-host.md](../multi-host.md)) adds an optional outbound mTLS connection to the Agent Gateway (`[remote]`), disabled by default.
- `host_id = "local"` identifies the local host; remote hosts receive a server-generated UUIDv7 during enrollment (M7+).
- `allowed_uid` should resolve to the `rspanel` service user; the agent additionally verifies peer credentials with `SO_PEERCRED`.
- File edit limits, upload limits and terminal timeouts are enforced by the agent; adjust them according to your operational needs and host capacity.

## 4. In-app settings

Some options are managed in **Settings** in the UI: site name, retention periods, default notification preferences, plugin global limits and security-related display options. Sensitive values (SMTP passwords, webhook secrets, database credentials) are write-only in the UI: they are stored encrypted and never returned in plaintext; only `has_password`/masked state is shown.

## 5. Ports and network

| Service | Default | Exposure |
|---------|---------|----------|
| Web/API (rspanel-server) | `127.0.0.1:7080` | Loopback; expose via HTTPS reverse proxy |
| Agent | Unix socket `/run/rspanel/agent.sock` | Local only; directory 0750 `root:rspanel`, socket 0660 |
| Managed services | per module (e.g. Nginx 80/443, MySQL 3306, PostgreSQL 5432, Redis 6379) | Managed by you; firewall rules apply |

## 6. Backups and recovery

- Back up `/var/lib/rspanel/server` (metadata database including WAL files, `master.key`, plugin/app catalog data) and `/etc/rspanel`.
- Keep `master.key` in a separate secure location from database backups where possible.
- For SQLite, use the online backup mechanism or stop the service before copying the database file together with `-wal`/`-shm`.
- Automated panel/database/site backups are planned for v0.2; until then use your own backup tooling.
- Multi-host configuration (M7+): `[agent_gateway]` in `server.toml` (disabled by default; mTLS 7443) and `[remote]` in `agent.toml` are documented in [multi-host.md](../multi-host.md) and [deployment.md](../deployment.md) §11; control-plane backups must also include the Gateway CA key/certificates.
