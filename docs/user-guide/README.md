# RsPanel User Guide

> **Document status: v0.1.0 implementation baseline (unreleased).** The core M1–M5 vertical slice is implemented and verified locally on Debian 12 arm64. Items marked as planned or future (TOTP, API tokens, ACME, managed databases, Compose stacks, alert delivery, WASM plugins, multi-host) are not active yet; see [roadmap.md](../roadmap.md).

RsPanel is a self-hosted Linux server operations panel: monitor the host, open a terminal and manage files, deploy websites and reverse proxies, run databases, manage containers and an app store, configure firewall/SSH security, and control users, roles, audit and alerts from a browser. v0.1 manages a single Linux host (`local`); the [multi-host extension design](../multi-host.md) defines how remote hosts will be registered and managed in later releases (v0.2/v0.3).

## Guide index

| Topic | Document |
|-------|----------|
| Install, initial setup, upgrade and uninstall | [install.md](install.md) |
| First login, dashboard and common tasks | [getting-started.md](getting-started.md) |
| Settings, ports, reverse proxy and database backend | [configuration.md](configuration.md) |
| Users, roles, 2FA, API tokens and permission model | [permissions.md](permissions.md) |
| FAQ, troubleshooting, recovery and known limitations | [troubleshooting.md](troubleshooting.md) |

## Supported platforms (v0.1 target)

| Distribution family | Package | Package manager |
|---------------------|---------|-----------------|
| Debian / Ubuntu | `.deb` | apt |
| Fedora / RHEL family | `.rpm` | dnf |
| Arch Linux | `.pkg.tar.zst` | pacman |

- Architectures: x86_64 and arm64.
- Requires systemd. Other init systems are not supported in v0.1.
- Multi-host (remote agents) is planned for v0.2/v0.3; v0.1 only manages the local host (`local`).
- See [install.md](install.md) for the validated matrix; platforms not tested are stated explicitly in release notes.

## Documentation languages

- English: this guide (`docs/user-guide/`).
- 简体中文：[docs/user-guide/zh-CN/README.md](zh-CN/README.md).

Engineering, architecture and security documentation lives in [../README.md](../README.md); contributions are described in [../../CONTRIBUTING.md](../../CONTRIBUTING.md).
