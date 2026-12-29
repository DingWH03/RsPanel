# FAQ, Troubleshooting and Known Limitations

> **Document status: v0.1.0 implementation baseline (unreleased).** The core M1–M5 vertical slice is implemented and verified locally on Debian 12 arm64. Items marked as planned or future (TOTP, API tokens, ACME, managed databases, Compose stacks, alert delivery, WASM plugins, multi-host) are not active yet; see [roadmap.md](../roadmap.md).

## 1. Frequently asked questions

**Which Linux systems are supported?**
Debian/Ubuntu (deb/apt), Fedora/RHEL family (rpm/dnf) and Arch Linux (pacman) on x86_64 and arm64, with systemd. Other distributions or non-systemd environments are not supported in v0.1.

**Is root required?**
Installing packages and generating the setup token require sudo/root. The web server itself runs as the unprivileged `rspanel` user; a separate `rspanel-agent` runs as root and only executes validated capabilities over a local Unix socket.

**Can I use an existing PostgreSQL/MySQL server for panel metadata?**
Yes, set `[database].url` in `/etc/rspanel/server.toml` and ensure the user can run migrations (or run them separately). Automatic data migration between backends is not provided in v0.1.

**Where are secrets stored? Can I lose them?**
Secrets are encrypted in the metadata database using a master key at `/var/lib/rspanel/server/master.key`. Back up both. If the master key is lost, encrypted credentials (database passwords, TLS private keys, TOTP secrets, notification secrets) cannot be decrypted.

**Can I manage multiple hosts?**
Not in v0.1. A single panel manages the local host (`local`) only. Remote agents and host switching are designed in [multi-host.md](../multi-host.md) (ADR-0013) and scheduled for v0.2 (multi-host foundation) and v0.3 (host groups, scoped RBAC/plugins, monitoring/alerts at scale). Remote agents never listen on inbound TCP: they connect outbound with mTLS to the control-plane Agent Gateway (7443).

**Why can't I access the panel from another machine?**
By default the server listens only on `127.0.0.1:7080`. Put it behind an HTTPS reverse proxy or change the bind address deliberately (not recommended without a firewall + HTTPS). See [configuration.md](configuration.md) and [../deployment.md](../deployment.md).

**How do SSH changes avoid locking me out?**
Changing SSH options applies a validated managed config fragment and starts a 60-second confirmation window on the agent. If you do not confirm from the panel in time (or the reload fails), the agent automatically restores the previous configuration. When changing the SSH port, allow the new port in the firewall before applying.

**What happens to my container data if I uninstall an app?**
Uninstalling stops the Compose stack and keeps data volumes/directories by default. Deleting data requires explicit confirmation. Backups are planned for v0.2.

**Do I need Docker to install RsPanel itself?**
No. The panel runs as native systemd services. Docker is optional and only needed for the container and app store features.

**Why is the audit log missing some read operations?**
Audit records security-relevant and mutating actions plus sensitive reads (credential reveal, terminal start/end, sensitive downloads). Ordinary read-only list views are generally not audited to keep volume manageable.

## 2. Troubleshooting

### The page does not load / 502 from reverse proxy

1. `systemctl status rspanel-server`
2. Check the listener: `ss -lntp | grep 7080` (should show `127.0.0.1:7080`).
3. Verify reverse proxy upstream address/port and that `proxy_pass` points to `http://127.0.0.1:7080`.
4. Check `journalctl -u rspanel-server -n 100 --no-pager`.

### API returns `503 host_offline` / `agent_unavailable`

This affects only the target host (`host_id` is included in the error response); `/readyz` and other hosts remain healthy.

1. `systemctl status rspanel-agent`
2. Check the runtime directory and socket: `ls -ld /run/rspanel` (expected `drwxr-x--- root rspanel`), `ls -l /run/rspanel/agent.sock` (expected `srw-rw---- root rspanel`). `/run/rspanel` is created by tmpfiles; if it is owned `root:root`, run `sudo systemd-tmpfiles --create /usr/lib/tmpfiles.d/rspanel.conf`.
3. Run `sudo rspanel-ctl doctor` for diagnostics.
4. Inspect `journalctl -u rspanel-agent -n 100 --no-pager`. Confirm the server runs as the `rspanel` user and `allowed_uid` in `agent.toml` matches. For multi-host (M7+) check Gateway 7443 reachability/NTP/certificate status and the host's `last_seen_at`.

### I get logged out immediately / CSRF errors behind a proxy

- Ensure the proxy passes `Host` and `X-Forwarded-Proto`.
- Set `public_url` and `trusted_proxies` in `server.toml`; only the proxy's address should be trusted.
- Access the panel via the same scheme/host configured in `public_url` (HTTPS). Check `cookie_secure` setting.

### Server fails to start after editing config

- Startup rejects unknown fields in `server.toml`/`agent.toml`; check for typos and remove unsupported keys.
- Check `journalctl -u rspanel-server -n 100` for config, database URL, or migration errors.
- Verify permissions on `/var/lib/rspanel/server` (owned by `rspanel:rspanel`, writable) and on database files.

### A site deployment job failed

Open **Jobs** (`/jobs`) and inspect the job log. Common causes:

- `nginx -t` validation failure: the previous configuration was kept and nothing was broken; fix the domain/upstream/options and reapply.
- Managed include directory not present in the main Nginx/OpenResty configuration: follow the panel hint to add the managed include (this change itself is validated and backed up).
- Port/domain conflict: adjust the site or existing configuration; conflicts are rejected before applying.

### SSH change asks for confirmation and I lost access

The agent automatically rolls back after the confirmation window if you do not confirm (the pending change is persisted, so the rollback also happens after an agent crash/restart, even if the server is unreachable). Wait for the window to expire, reconnect using the previous settings, and verify the firewall allows the new SSH port before trying again. If you are completely locked out, use out-of-band console/host provider access and restore the backup under `/etc/ssh/sshd_config.d/` (remove `99-rspanel.conf`) then reload sshd.

### Plugin fails or times out

- Check the plugin status/error in the Plugins page and server logs.
- Ensure the plugin ABI matches the panel version and required permissions were granted.
- Plugins are limited in memory and execution time; adjust resource limits in settings only if you trust the plugin and the host has capacity.

### Disk is filling up

- Adjust retention in settings/`server.toml` (audit days, job logs, metrics).
- Check job logs/audit volume and container logs (Docker log rotation should be configured on the host).
- Back up and clean old site/agent backups under `/var/lib/rspanel/agent/` if needed (keep `operations/`/`pending/` intact; they are bounded recovery state).

## 3. Known limitations (v0.1)

- Single-host management only in v0.1; the multi-host extension (outbound mTLS Agent Gateway, host enrollment/certificates, `host_id` context, host-scoped RBAC/plugins, job reconciliation, rolling upgrades) is designed in [multi-host.md](../multi-host.md) and planned for v0.2/v0.3.
- Single server instance only (no HA/multiple writers).
- No scheduled tasks or automated backup/restore yet (planned for v0.2); use external tooling for backups in the meantime.
- No PHP runtime management, DNS-01 ACME, WAF, or SSH public-key management in v0.1.
- Plugin capabilities are intentionally limited (no filesystem/network WYSIWYG, no terminal or arbitrary host execution); plugin ABI is at v1 and may evolve.
- Metadata database switching does not migrate data automatically.
- Non-systemd Linux, Windows and macOS hosts are unsupported.
- User guide is bilingual (zh-CN/en); other languages are planned later.

## 4. Getting help and reporting security issues

- Usage questions/bugs: use GitHub Issues with reproduction steps, environment (OS/arch/version/database backend), expected vs actual behavior, and relevant logs (redact secrets).
- Security vulnerabilities: do **not** open a public issue; report privately through GitHub Security Advisories. See [../../SECURITY.md](../../SECURITY.md).
