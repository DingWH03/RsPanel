# Users, Permissions and Security

> **Document status: v0.1.0 implementation baseline (unreleased).** The core M1–M5 vertical slice is implemented and verified locally on Debian 12 arm64. Items marked as planned or future (TOTP, API tokens, ACME, managed databases, Compose stacks, alert delivery, WASM plugins, multi-host) are not active yet; see [roadmap.md](../roadmap.md).

## 1. Roles and permissions

RsPanel uses role-based access control (RBAC). Permissions are named `resource:action`.

### Built-in roles

| Role | Summary |
|------|---------|
| `super_admin` | Full access (`*`), including users, roles, plugins, settings and secrets reveal. At least one enabled SuperAdmin must always exist. |
| `operator` | Day-to-day operations: host monitoring/services, terminal, files, sites/certificates, databases, containers, apps, firewall/SSH/fail2ban/baseline, alerts, audit read, plugins read, secrets reveal. Cannot manage users, roles, plugin installation/permissions or global settings. |
| `viewer` | Read-only access to module data and audit; no terminal, no secret reveal, no changes. |

Built-in roles cannot be deleted and their permission sets cannot be modified. SuperAdmins can create custom roles from the permission catalog to grant a narrower or different set of permissions.

### Permission catalog (v0.1)

`hosts:read`, `hosts:manage` (host enrollment/lifecycle, v0.2+; v0.1 `hosts:read` for viewing `local`), `host:read`, `host:manage`, `terminal:use`, `files:read`, `files:write`, `sites:read`, `sites:manage`, `databases:read`, `databases:manage`, `containers:read`, `containers:manage`, `apps:read`, `apps:manage`, `security:read`, `security:manage`, `users:read`, `users:manage`, `audit:read`, `alerts:read`, `alerts:manage`, `plugins:read`, `plugins:manage`, `settings:read`, `settings:manage`, `secrets:reveal`. Planned for v0.2: `scheduler:read/manage`, `backups:read/manage`.

### Important notes

- Permissions are enforced by the server on every API, WebSocket, SSE topic and file download; hiding buttons in the UI is not a security boundary.
- `secrets:reveal` allows viewing/copying plaintext credentials (for example database passwords). Every reveal is audited and should be granted sparingly.
- The `operator` profile is powerful (root-level capabilities through the agent). Treat it as an administrator role for daily operations; use custom roles for narrower access.
- Multi-host scope (v0.2/v0.3, see [multi-host.md](../multi-host.md)): roles can be bound to `global`, a host group, or a single host; tokens and plugin `capability:<id>@<scope>` permissions carry the same host scope. Effective permissions are checked per target `host_id`; v0.1 only uses global/`local`.

## 2. Account security

- Passwords are hashed with Argon2id; password policy requires at least 10 characters and rejects common weak passwords.
- **TOTP 2FA**: enable in personal settings (requires password confirmation). Save the one-time recovery codes shown at setup; each recovery code works once.
- Sessions: default idle timeout 2 hours, absolute timeout 24 hours. You can list and revoke your sessions; disabling a user or changing a password revokes related sessions.
- Login attempts are rate-limited; repeated failures trigger backoff/temporary lockouts.

## 3. API tokens

Create tokens in personal settings for scripts/CI:

- The token is shown only once (`rsp_<id>_<secret>`); the server stores only a hash.
- Choose scopes (a subset of your permissions; if omitted, the token defaults to the read-only subset `*:read` — no write, terminal or secret-reveal permissions), an optional host scope (v0.1 `all`; multi-host M7+ can restrict to hosts/host groups), an optional expiry and a descriptive name. Effective permissions are the intersection of your user permissions, token scopes and host scope. Secrets are shown once.
- Tokens cannot be used for interactive login; they are sent as `Authorization: Bearer <token>`. Revoking a token takes effect immediately; last-used time is recorded.
- Store tokens securely; do not paste them into shared logs or issue trackers.

## 4. Security defaults and hard rules

- The web server listens on `127.0.0.1:7080` by default and runs as the unprivileged `rspanel` user. Privileged operations are executed by `rspanel-agent` (root) over a local Unix socket with strict capability validation.
- First-time setup requires a one-time token generated on the host with `sudo rspanel-ctl setup-token`.
- Session cookies are `HttpOnly` and `SameSite=Strict`; authenticated state-changing requests require a CSRF token. Use HTTPS via a reverse proxy in production.
- Dangerous actions (deleting data, SSH/firewall changes, uninstalling apps with data, revealing secrets) require explicit confirmation and are recorded in the audit log.
- Secrets (TLS private keys, database passwords, SMTP/webhook secrets, TOTP secrets) are encrypted at rest with envelope encryption and never logged in plaintext.
- Plugins run in a WASM sandbox in the unprivileged server process with no default permissions; capability calls and high-risk operations are unavailable unless explicitly granted and supported.

## 5. Administrator recovery

- Lost SuperAdmin password: on the host run `sudo rspanel-ctl reset-admin --username <name>` to generate a one-time reset token (or follow the command's prompt). This action is local-only and audited.
- Lost TOTP device: use a recovery code; if none remain, an administrator with host access can use the CLI recovery path. Plan recovery code storage before enabling 2FA.
