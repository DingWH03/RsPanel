# Support

RsPanel is a volunteer-maintained open-source project. This page explains where to get help and what information to include.

## Where to ask

- **Bugs and feature requests**: open an issue using the templates on [GitHub Issues](https://github.com/DingWH03/RsPanel/issues).
- **Usage questions and troubleshooting**: read the [User Guide](docs/user-guide/README.md) / [简体中文用户手册](docs/user-guide/zh-CN/README.md) first, then open a question issue if the guide does not answer it.
- **Security vulnerabilities**: follow [SECURITY.md](SECURITY.md) and report privately through GitHub Security Advisories; never post exploit details or real credentials publicly.
- **Contributing**: see [CONTRIBUTING.md](CONTRIBUTING.md), [GOVERNANCE.md](GOVERNANCE.md), and the workspace skill `.opencode/skills/rspanel-workflow/SKILL.md`.

## Project status

RsPanel **v0.1.0** is released. Bug reports, usage questions and feature requests are welcome; check [docs/features.md](docs/features.md), [CHANGELOG.md](CHANGELOG.md) and the [user guide](docs/user-guide/README.md) first. Future plans are tracked in [docs/roadmap.md](docs/roadmap.md).

## Supported platforms (v0.1 target)

| Dimension | Target |
|-----------|--------|
| Linux distributions | Debian/Ubuntu (deb/apt), Fedora/RHEL family (rpm/dnf), Arch Linux (pacman) |
| CPU architectures | x86_64, arm64 |
| Init system | systemd (required) |
| Metadata database | SQLite default; PostgreSQL / MySQL optional |
| Browsers | Current Chromium, Firefox, Safari |

Platforms not covered by validation are listed as unverified in release notes. Non-systemd Linux, Windows and macOS hosts are not supported.

## Before opening an issue

1. Check the user guide and troubleshooting pages (EN / zh-CN).
2. Search existing issues and discussions to avoid duplicates.
3. Include: RsPanel version/commit, distribution and architecture, metadata database backend, deployment method (package/container/manual), steps to reproduce, expected vs actual behavior, relevant logs from `journalctl -u rspanel-server -u rspanel-agent` with secrets redacted.
4. Do not paste passwords, API tokens, private keys, session cookies, database connection strings or unredacted subscription URLs.

## Response expectations

This is a best-effort community project; response times vary. Security reports follow the process in [SECURITY.md](SECURITY.md). Feature requests are not promises of implementation; see [GOVERNANCE.md](GOVERNANCE.md) and [docs/roadmap.md](docs/roadmap.md).
