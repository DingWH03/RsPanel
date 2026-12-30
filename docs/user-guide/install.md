# Installation, Initial Setup and Uninstall

> **Document status: v0.1.0 implementation baseline (unreleased).** The core M1–M5 vertical slice is implemented and verified locally on Debian 12 arm64. Items marked as planned or future (TOTP, API tokens, ACME, managed databases, Compose stacks, alert delivery, WASM plugins, multi-host) are not active yet; see [roadmap.md](../roadmap.md).

## 1. Requirements

- Linux with systemd: Debian/Ubuntu, Fedora/RHEL family, or Arch Linux.
- CPU architecture: x86_64 or arm64.
- Root (or sudo) access to install packages and run `rspanel-ctl`.
- Recommended: a domain name and a reverse proxy (Caddy/Nginx) for HTTPS access.
- The panel listens on `127.0.0.1:7080` by default. Do not expose this port directly to the internet.

## 2. Install

> RsPanel uses a dedicated system user/group `rspanel` (no login shell) for the unprivileged `rspanel-server`; `rspanel-agent` runs as root and only talks to the local server over `/run/rspanel/agent.sock` (`0660 root:rspanel`).

Download the package for your distribution and architecture from the release page, verify checksums if provided, then install:

```bash
# Debian / Ubuntu (example: arm64)
sudo apt install ./rspanel_0.1.0_arm64.deb

# Fedora / RHEL family (example: aarch64)
sudo dnf install ./rspanel-0.1.0-1.aarch64.rpm

# Arch Linux (example: aarch64)
sudo pacman -U rspanel-0.1.0-1-aarch64.pkg.tar.zst
```

The package installs:

- `/usr/bin/rspanel-server`, `/usr/bin/rspanel-agent`, `/usr/bin/rspanel-ctl`
- systemd units `rspanel-agent.service` and `rspanel-server.service`
- the unprivileged system user/group `rspanel`
- configuration templates under `/etc/rspanel/` (existing configs are never overwritten)
- state directories under `/var/lib/rspanel/`

## 2.1 Optional dependencies

The package does not force-install Docker or Nginx. They can be installed on demand from **Containers**, **App Store** or **Sites** (the panel uses the distro package manager through the privileged agent, enables the systemd service and validates it). Existing installations and configuration are preserved.

## 3. Start services and initialize the administrator

The package enables and starts both `rspanel-agent` and `rspanel-server` automatically. Check (or start manually if your package policy did not enable them; the command is idempotent):

```bash
systemctl status rspanel-agent rspanel-server
sudo systemctl enable --now rspanel-agent rspanel-server

# Generate a one-time setup token (valid for 24 hours)
sudo rspanel-ctl setup-token
```

Open `http://127.0.0.1:7080` (or your HTTPS reverse-proxy URL), enter the setup token, and create the first **SuperAdmin** account with a strong password. You may enable TOTP two-factor authentication immediately or later. After initialization the setup endpoint is permanently disabled.

> Setup tokens can only be generated on the host by an administrator with root/sudo access. Keep the token private; it is shown once.

## 4. Recommended HTTPS access

Run the panel behind a reverse proxy such as Caddy or Nginx and keep port 7080 bound to loopback. Example Caddyfile:

```caddy
panel.example.com {
    reverse_proxy 127.0.0.1:7080
}
```

Set `public_url` and `trusted_proxies` in `/etc/rspanel/server.toml` (see [configuration.md](configuration.md) and [../deployment.md](../deployment.md) for a full Nginx example with SSE/WebSocket settings). Configuration file permissions: `server.toml` is `root:rspanel 0640` (0600 if it contains a database password), `agent.toml` is `root:root 0600`.

## 5. Upgrade

Use your distribution package manager with the new package file (`apt install ./...deb`, `dnf upgrade`, `pacman -U ...`). Before upgrading, back up `/var/lib/rspanel/server` (including `master.key`) and `/etc/rspanel`. Services are restarted by the package; database migrations run automatically on server start and are designed to remain compatible with the previous release for one version cycle. Read the release notes for version-specific instructions.

## 6. Uninstall

Removing the package stops and removes the binaries, systemd units and package-owned files. By default, `/var/lib/rspanel` and `/etc/rspanel` are preserved to avoid data loss. If you really want to remove everything:

1. Remove sites, databases, containers/apps and other managed resources you no longer need through the panel or manually.
2. Stop and remove the services and package.
3. Back up and delete `/var/lib/rspanel` and `/etc/rspanel` manually.

Never delete `master.key` unless you no longer need any encrypted credentials stored in the panel database.
