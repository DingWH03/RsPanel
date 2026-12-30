# RsPanel

**English** | [简体中文](README.zh-CN.md)

RsPanel is an open-source Linux server operations panel modeled on the core capabilities of mature server management panels: manage host monitoring, terminal and files, websites and reverse proxies, databases, containers and an app store, firewall and security, users/RBAC/audit/alerts from a browser.

> **Naming**: **RsPanel** is the public product name. Repository, crate, binary, system user/path and protocol identifiers keep their lowercase technical names (`rspanel`, `rspanel-server`, `rspanel-agent`, `rspanel-ctl`, `/etc/rspanel`, `rspanel_*` packages, `rspanel.dev`, etc.).

> **Status: v0.1.0 implementation baseline (unreleased).** Core M1–M5 vertical slices are implemented and verified locally on Debian 12 arm64; remaining work and known gaps are tracked in [docs/roadmap.md](docs/roadmap.md) and [docs/features.md](docs/features.md).
> This repository currently contains product, architecture, detailed design, module design, multi-host extension design, ADRs, roadmap, CI/release configuration and user documentation. Implementation follows the milestones in [docs/roadmap.md](docs/roadmap.md); after each acceptance round [docs/features.md](docs/features.md) and [CHANGELOG.md](CHANGELOG.md) are updated.

## Design highlights

- **Stack**: Rust (axum + sqlx + utoipa) backend; React + TypeScript (Vite + TanStack Query + Tailwind CSS) frontend; REST/OpenAPI, WebSocket and SSE.
- **Two-process privilege model**: `rspanel-server` runs as an unprivileged `rspanel` user (web API, SPA, metadata, orchestration); `rspanel-agent` runs as root and executes controlled host operations over a Unix Domain Socket.
- **Multi-host extension design**: documented from day one ([docs/multi-host.md](docs/multi-host.md), ADR-0013) — one control plane + many agents; remote agents never listen on inbound TCP and connect outbound with mTLS to an Agent Gateway; `host_id` spans data, API, jobs, audit, alerts, plugins and RBAC. v0.1 ships single-host local only and reserves the contracts.
- **Storage**: embedded SQLite (WAL) by default; PostgreSQL / MySQL selectable through repository abstractions. Secrets are envelope-encrypted before storage.
- **Packaging & deployment**: systemd services; deb (Debian/Ubuntu), rpm (Fedora/RHEL family) and pacman (Arch) packages for x86_64 and arm64.
- **Extensibility**: built-in modules, declarative app-store templates, and a WASM Component Model plugin system with a controlled host ABI, manifest permissions, resource limits and signatures.
- **Documentation-driven development**: requirements, architecture, detailed design, module boundaries, protocols and ADRs come first; features, roadmap and archive are kept separate. The workspace agent guide lives in [.opencode/skills/rspanel-workflow/SKILL.md](.opencode/skills/rspanel-workflow/SKILL.md).
- **License**: MIT.

## Documentation map

See [docs/README.md](docs/README.md) for the full index.

| Goal | Entry point |
|------|-------------|
| Positioning, scope and non-goals | [docs/product-requirements.md](docs/product-requirements.md) |
| Actors, use cases and core interactions | [docs/use-cases.md](docs/use-cases.md) |
| Layering, process topology, module boundaries | [docs/architecture.md](docs/architecture.md) |
| Key flows, state machines, failure handling | [docs/detailed-design.md](docs/detailed-design.md) |
| Multi-host extension design | [docs/multi-host.md](docs/multi-host.md) |
| Per-module responsibilities, interfaces, acceptance | [docs/modules/README.md](docs/modules/README.md) |
| Internal/external protocols and events | [docs/protocols.md](docs/protocols.md) |
| Browser API conventions and error catalog | [docs/api/README.md](docs/api/README.md) |
| Data model and migration strategy | [docs/data-model.md](docs/data-model.md) |
| Threat model and security constraints | [docs/security-model.md](docs/security-model.md) |
| Architecture decision records | [docs/adr/README.md](docs/adr/README.md) |
| Plan and current status | [docs/roadmap.md](docs/roadmap.md) / [docs/features.md](docs/features.md) |
| Development, testing and CI | [docs/development.md](docs/development.md) / [docs/testing.md](docs/testing.md) / [docs/ci.md](docs/ci.md) |
| Release process and deployment | [docs/release-process.md](docs/release-process.md) / [docs/deployment.md](docs/deployment.md) |
| Governance, support and security | [GOVERNANCE.md](GOVERNANCE.md) / [SUPPORT.md](SUPPORT.md) / [SECURITY.md](SECURITY.md) / [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) |
| User guide | [English](docs/user-guide/README.md) / [简体中文](docs/user-guide/zh-CN/README.md) |

## Quick start (planned)

> The commands below describe the v0.1 target shape and are not usable until implementation lands.

```bash
# Debian / Ubuntu (package enables and starts rspanel-agent + rspanel-server)
sudo apt install ./rspanel_0.1.0_arm64.deb
# Fedora / RHEL family
sudo dnf install ./rspanel-0.1.0-1.aarch64.rpm
# Arch Linux
sudo pacman -U rspanel-0.1.0-1-aarch64.pkg.tar.zst

# Check services (or start manually if your package policy did not enable them)
systemctl status rspanel-agent rspanel-server
sudo systemctl enable --now rspanel-agent rspanel-server

# Create the first administrator bootstrap token (valid 24h, printed once)
sudo rspanel-ctl setup-token
```

Then open `http://127.0.0.1:7080` (loopback only by default; put it behind an HTTPS reverse proxy) and finish administrator setup with the token. Before a setup token exists the server stays in a safe uninitialized waiting state. See the [install guide](docs/user-guide/install.md) and [deployment guide](docs/deployment.md).

## Repository layout (planned)

```text
RsPanel/                    # local directory / GitHub repository
├── crates/                 # Rust workspace (server / agent / gateway / domain modules / storage / proto / plugin)
├── web/                    # React + TypeScript frontend
├── config/                 # server.toml.example / agent.toml.example (real *.toml ignored)
├── docs/                   # Engineering docs, ADRs, API, module design, archive and user guides
├── packaging/              # deb / rpm / pacman, systemd units, sysusers/tmpfiles, agent-only packages
├── scripts/                # Docs/version/release checks and developer helper scripts
├── .github/                # Workflows, actions, CODEOWNERS, dependabot, issue/PR templates
├── .opencode/skills/       # Workspace development skill (rspanel-workflow)
├── Cargo.toml / Cargo.lock
├── VERSION
├── CHANGELOG.md
├── CONTRIBUTING.md / GOVERNANCE.md / SUPPORT.md / SECURITY.md / CODE_OF_CONDUCT.md
└── LICENSE
```

Today the repository contains `docs/`, governance/CI/config templates, scripts and the workspace skill; code directories (`crates/`, `web/`, packaging build scripts) are created from milestone M1.

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md), [GOVERNANCE.md](GOVERNANCE.md), [docs/development.md](docs/development.md) and the workspace skill [.opencode/skills/rspanel-workflow/SKILL.md](.opencode/skills/rspanel-workflow/SKILL.md). Documentation is part of the code: protocol, data-model, permission, security-default or user-visible behavior changes must update docs and ADRs in the same change.

## License

[MIT](LICENSE) © 2026 DingWH03
