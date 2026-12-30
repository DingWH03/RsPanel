# Implemented Features (English)

This file records **implemented and locally verified** user-facing capabilities grouped by major feature. Unfinished items live only in [roadmap.md](roadmap.md).

> Status: **v0.1.0 unreleased (M1–M5 vertical-slice baseline)**. Verified locally on Debian 12 arm64; cross-distro/architecture matrices and E2E remain on the roadmap.

## v0.1.0 (unreleased)

### Engineering & Core Contracts
- Rust workspace with 19 crates and enforced dependency boundaries; core ID/time/permission/config loading (rejecting unknown fields) and config templates (v0.1.0)
- Three-backend migration SQL (SQLite/PostgreSQL/MySQL) with SQLx `Any` storage; SQLite verified (v0.1.0)
- OpenAPI 3.1 export (`rspanel-ctl export-openapi`) and generated frontend API path/type manifest (v0.1.0)
- React + TypeScript + Vite SPA embedded in `rspanel-server`, with zh-CN/en i18n and light/dark themes (v0.1.0)

### Authentication, Sessions & RBAC
- First-run setup token flow (`rspanel-ctl setup-token`), `/api/v1/auth/setup|login|logout|me|status|csrf` (v0.1.0)
- Argon2id password hashing, HttpOnly/SameSite=Strict session cookie, absolute/idle expiry, CSRF header validation (v0.1.0)
- Built-in `super_admin`/`operator`/`viewer` roles, custom roles and permission checks; user CRUD/disable/password reset (v0.1.0)
- Offline admin password reset via `rspanel-ctl reset-admin` (v0.1.0)

### Server ↔ Agent Local UDS Loop
- Agent listens only on UDS `/run/rspanel/agent.sock` (0660), validates SO_PEERCRED allowed UID, HTTP JSON-RPC with `X-Rspanel-Host-Id` consistency check (v0.1.0)
- Capability discovery and health (`/health/v1`, `host.info`, `pkg.info`); mutating operations record local operation status via `operations.list/status` (v0.1.0)
- `rspanel-ctl doctor` checks config, master key, database and Agent connectivity (v0.1.0)

### Host Monitoring, Operations & Jobs
- `/proc` host metrics (CPU/memory/swap/load/disks/network/process count) with short in-agent history; overview/health/metrics APIs and dashboard page (v0.1.0)
- Process list/sort/search and TERM/KILL (confirmation + audit); systemd service list/actions and log tail (v0.1.0)
- Service actions create Job records/logs, execute in background, and emit `job.finished` SSE; Jobs page and log viewer (v0.1.0)
- Authenticated SSE `/api/v1/events` with heartbeat (v0.1.0)

### Terminal & Files
- Web terminal: session creation, Agent PTY, dedicated UDS framed stream socket, server WebSocket bridge for binary I/O and resize/close, xterm.js page (v0.1.0)
- File manager: safe path resolution, listing, stat/etag, read/write with conflict detection and atomic writes, upload/download, mkdir/rename/remove/chmod, tar.gz archive/extract, Files page (v0.1.0)

### Sites, Databases, Containers, Apps & Security
- Nginx/OpenResty detection, static/reverse-proxy config render/validate/write/reload, site CRUD and frontend page; Certificates navigation placeholder (v0.1.0)
- Database engine capability detection (MySQL/PostgreSQL/Redis) and TCP connectivity test API/page (v0.1.0)
- Docker detection, container list/start/stop/restart (when installed), image list API/page; built-in app template preview and managed stack placeholder API/page (v0.1.0)
- Security overview: firewall/SSH/fail2ban status and baseline checks (read-only; mutations/auto-rollback remain on roadmap) (v0.1.0)

### Audit, Alerts & Plugin Foundation
- Audit records/query API and Audit page for mutations and auth events (v0.1.0)
- Alert rule/channel CRUD storage and event query API/page; evaluator/notification dispatch not yet wired (v0.1.0)
- Plugin manifest/permission/signature policy validation, HMAC UI ticket library, plugin list/UI-ticket API and page; WASM runtime/installation not enabled (v0.1.0)

### Log Center, Fixed-Path Archives & Login/Connection Monitoring
- Panel binaries (`rspanel-server`/`rspanel-agent`/`rspanel-ctl`) write structured JSON-line logs to fixed paths (`/var/log/rspanel/{server,agent,ctl}/`), rotate at 20 MiB or daily UTC rollover, gzip-compress closed files into sibling `archive/`, retain 30 days with an archive size cap, and fall back to stderr on write failure (v0.1.0)
- New `/logs` log center: panel logs (server/agent/ctl with level/keyword filters and archive download), systemd unit logs via parameterized journalctl, fixed-path site access/error logs, container `docker logs`, and a Logins & Connections view; new `logs:read`/`logs:manage` permissions with download/cleanup audit (v0.1.0)
- Managed sites write `/var/log/nginx/rspanel-<site>-{access,error}.log` (or OpenResty log dir) and the Agent maintains `/etc/logrotate.d/rspanel-nginx` (daily, gzip, 14 rotations); Docker first-install keeps `json-file` 10m×3 rotation config (v0.1.0)
- New small SQL monitoring table `access_events` with retention cleanup: panel login/logout/setup/login-failure and SSH authentication success/failure events (Agent parses journald; Server batches every 10s with content-hash dedup into SQL), retained 90 days by default; background retention prunes `audit_logs`/`job_logs`/`jobs`/`access_events`; raw system/site/container logs are never stored in SQL (v0.1.0)
- `rspanel-ctl setup-token`/`reset-admin` write `ctl` logs and SQL operation audit without plaintext token/password; `logs.cleanup` prunes panel archives or runs SQL retention cleanup with confirmation (v0.1.0)

### Optional Component Provisioning
- Component detection API and whitelisted one-click installation (`nginx`, `docker`): distro package mapping (apt/dnf/pacman), asynchronous Agent Job, systemd enablement and health checks (`nginx -t` / `docker info`); Docker first-install writes default log-rotation `daemon.json` without overwriting existing config; frontend prompts and progress on Sites/Containers/Apps pages when a dependency is missing (v0.1.0)

### Settings, Packaging & Installation
- System settings read/update (site name, language, retention whitelist + audit) and page (v0.1.0)
- systemd units, sysusers, tmpfiles, deb/rpm/pacman build scripts with config preservation (v0.1.0)
- Local Debian arm64 `.deb` install, systemd startup, setup token, login, dashboard/terminal/files/sites/users/audit/settings API verification (v0.1.0)

## Notes

- TOTP, API tokens, rate limiting, job cancel/recovery, alert evaluation/delivery, WASM runtime, certificates/ACME, managed database operations, Compose/stacks deployment and SSH rollback hardening remain on the roadmap.
