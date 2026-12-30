# Getting Started

> **Document status: v0.1.0 implementation baseline (unreleased).** The core M1–M5 vertical slice is implemented and verified locally on Debian 12 arm64. Items marked as planned or future (TOTP, API tokens, ACME, managed databases, Compose stacks, alert delivery, WASM plugins, multi-host) are not active yet; see [roadmap.md](../roadmap.md).

## 1. Sign in

1. Open the panel URL (default `http://127.0.0.1:7080` or your HTTPS domain).
2. On first use, complete setup with the one-time token from `sudo rspanel-ctl setup-token`.
3. Sign in with your username and password. If TOTP is enabled, enter the 6-digit code (or a recovery code).

## 2. Dashboard

The dashboard shows:

- host information (hostname, OS, kernel, architecture, uptime)
- live CPU, memory, swap, disk and network usage with short history charts
- load averages and process/service shortcuts
- agent connection state and active alerts

If the host agent is unavailable, the top bar shows an offline indicator and host-dependent actions are disabled; data stored in the panel (users, settings, audit, site/database/app records) remains viewable.

## 3. Common tasks

### Open a terminal

Go to **Host → Terminal**, open a new session and run commands interactively. Terminal sessions require the `terminal:use` permission, time out after inactivity (default 30 minutes), and start/end events are recorded in the audit log.

### Manage files

Go to **Host → Files**. You can browse directories, upload/download files, edit small text files, rename/copy/move/delete entries, change permissions, and compress/extract archives. Write operations require the `files:write` permission. Large uploads are streamed and never fully buffered in memory.

### Back up and upgrade the panel

Open **Settings** to view effective panel operations info and download a panel backup (`POST /api/v1/system/backup/export`). The tar.gz contains a consistent SQLite snapshot and `server.toml` (for SQLite backend); `master.key` is intentionally **not** included and must be backed up separately. Restore offline on the host with `sudo rspanel-ctl restore-backup --file <archive.tar.gz> --yes` (add `--restore-config` to restore `server.toml`); stop `rspanel-server` first or pass `--force`. Upgrade guidance is shown in Settings; install the matching deb/rpm/pacman package with the system package manager and run `sudo rspanel-ctl doctor` afterwards.

### View logs and login/connection monitoring

Open **Log Center** (`/logs`) to inspect panel logs (`server`/`agent`/`ctl`), systemd service logs, managed site access/error logs, container logs, and a **Logins & Connections** view. Panel logs are written to fixed paths under `/var/log/rspanel/{server,agent,ctl}/` and rotated/compressed into `.log.gz` archives (downloadable from the panel). Panel login/logout/failures and SSH authentication events are stored as small records in the SQL metadata database (`access_events`, default 90-day retention); raw service/site/container logs stay on disk (journald, `/var/log/nginx/rspanel-*`, Docker `json-file`). Viewing/downloading/cleanup requires `logs:read`/`logs:manage` and is audited.

### Install optional dependencies (Docker / Nginx)

RsPanel packages do **not** force-install Docker or Nginx. When you open **Containers**, **App Store** or **Sites** and the required component is missing, the page shows an install prompt with a one-click **Install & enable** button. The panel runs the distro package manager through its privileged agent as an auditable background Job, enables the systemd service, validates it (`nginx -t` / `docker info`) and refreshes the page. Existing installations are reused; existing `/etc/docker/daemon.json` or Nginx configuration is not overwritten.

### Create a website or reverse proxy

1. Ensure a web server (OpenResty or Nginx) is installed from **Sites** (the panel offers an install action when detected capabilities allow it).
2. Create a site: choose static site or reverse proxy, add domains, root path or upstream, and optionally bind a certificate.
3. The panel validates the configuration, applies it with backup/rollback, and reloads the web server. Failures leave the previous configuration intact.
4. Upload or request an ACME (HTTP-01) certificate from the Certificates page (within the Sites section, `/certificates`).

### Manage databases

Open **Databases**, install or adopt an instance (MySQL/MariaDB, PostgreSQL, Redis), start/stop it, and manage databases and accounts. Passwords are encrypted at rest and masked in list views; revealing them requires `secrets:reveal` and is audited.

### Manage containers and apps

- **Containers**: inspect status, start/stop/restart/remove, view logs and stats, open an exec terminal; manage images, networks and volumes. If Docker is not installed, the panel offers guided installation.
- **Apps**: browse built-in declarative app templates, fill required variables, and deploy as a managed Compose stack under `/opt/rspanel/stacks/`. Uninstalling keeps data volumes by default; deleting data requires explicit confirmation.

### Firewall, SSH and security baseline

Open **Security** to view and edit firewall rules (UFW or firewalld), harden SSH options (whitelisted keys only), manage fail2ban jails, and run the security baseline check.

SSH changes use a confirmation window (default 60 seconds): after applying, verify you can still connect and click confirm in the panel. If you do not confirm in time, or the reload/connectivity check fails, the agent automatically restores the previous configuration; the pending change is persisted, so the agent also recovers/rolls back after an agent restart. When changing the SSH port, allow the new port in the firewall first.

### Audit and alerts

- **Audit** lists security-relevant and write operations with filters (user, action, resource, result, time).
- **Alerts** lets you create rules (metric thresholds, events, certificate expiry, agent offline), configure SMTP/Webhook channels, send test notifications and review triggered events.

### Users, roles and API tokens

SuperAdmins can create users and assign built-in (`super_admin`, `operator`, `viewer`) or custom roles. Each user can enable TOTP and create scoped API tokens (shown once) for automation. See [permissions.md](permissions.md).

### Plugins

SuperAdmins can install `.rspanel-plugin` packages, review declared permissions (including host scope), grant them, and enable/disable/uninstall plugins. Signature policy: when no trust root is configured, unsigned packages are allowed but marked `unsigned` and require explicit administrator confirmation; once a signing trust root is configured, signatures are mandatory and invalid/unknown signatures are rejected. Plugins run in a WASM sandbox and only get the permissions explicitly granted.

## 4. Understanding long-running operations

Operations such as installing packages, applying site configurations, pulling images or deploying apps run as background **Jobs**. Open **Jobs** (`/jobs`) to see progress and logs; you can leave the page and return to the job details. Failed jobs keep their logs for troubleshooting; dangerous configuration changes are rolled back automatically when possible.

## 5. Multi-host (planned for v0.2/v0.3)

v0.1 manages the local host (`local`) only. The multi-host extension design is documented in [multi-host.md](../multi-host.md): a host selector in the top bar, remote agents that connect outbound with mTLS to the control-plane Agent Gateway (7443), host-scoped resources/jobs/audit/events and host-scoped roles, tokens and plugin permissions. Nothing in this section is active in v0.1.
