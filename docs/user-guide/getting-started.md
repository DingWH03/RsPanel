# Getting Started

> Status: v0.1 planning baseline. Screens and menu names may be adjusted during implementation.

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

### Create a website or reverse proxy

1. Ensure a web server (OpenResty or Nginx) is installed from **Sites** (the panel offers an install action when detected capabilities allow it).
2. Create a site: choose static site or reverse proxy, add domains, root path or upstream, and optionally bind a certificate.
3. The panel validates the configuration, applies it with backup/rollback, and reloads the web server. Failures leave the previous configuration intact.
4. Upload a certificate or request an ACME (HTTP-01) certificate from the Certificates page.

### Manage databases

Open **Databases**, install or adopt an instance (MySQL/MariaDB, PostgreSQL, Redis), start/stop it, and manage databases and accounts. Passwords are encrypted at rest and masked in list views; revealing them requires `secrets:reveal` and is audited.

### Manage containers and apps

- **Containers**: inspect status, start/stop/restart/remove, view logs and stats, open an exec terminal; manage images, networks and volumes. If Docker is not installed, the panel offers guided installation.
- **Apps**: browse built-in declarative app templates, fill required variables, and deploy as a managed Compose stack under `/opt/rspanel/stacks/`. Uninstalling keeps data volumes by default; deleting data requires explicit confirmation.

### Firewall, SSH and security baseline

Open **Security** to view and edit firewall rules (UFW or firewalld), harden SSH options (whitelisted keys only), manage fail2ban jails, and run the security baseline check.

SSH changes use a confirmation window (default 60 seconds): after applying, verify you can still connect and click confirm in the panel. If you do not confirm in time, the agent automatically restores the previous configuration. When changing the SSH port, allow the new port in the firewall first.

### Audit and alerts

- **Audit** lists security-relevant and write operations with filters (user, action, resource, result, time).
- **Alerts** lets you create rules (metric thresholds, events, certificate expiry, agent offline), configure SMTP/Webhook channels, send test notifications and review triggered events.

### Users, roles and API tokens

SuperAdmins can create users and assign built-in (`super_admin`, `operator`, `viewer`) or custom roles. Each user can enable TOTP and create scoped API tokens (shown once) for automation. See [permissions.md](permissions.md).

### Plugins

SuperAdmins can install signed/unsigned `.rspanel-plugin` packages, review declared permissions, grant them, and enable/disable/uninstall plugins. Plugins run in a WASM sandbox and only get the permissions explicitly granted.

## 4. Understanding long-running operations

Operations such as installing packages, applying site configurations, pulling images or deploying apps run as background **Jobs**. The UI shows progress and logs; you can leave the page and return to the job details. Failed jobs keep their logs for troubleshooting; dangerous configuration changes are rolled back automatically when possible.
