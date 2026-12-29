# rspanel

**English** | [简体中文](README.zh-CN.md)

rspanel is an open-source Linux server operations panel modeled on 1Panel's core capabilities: manage host monitoring, terminal and files, websites and reverse proxies, databases, containers and an app store, firewall and security, users/RBAC/audit/alerts from a browser.

> **Status: documentation baseline (v0.1.0, implementation not started).**
> This repository currently contains product, architecture, detailed design, module design, ADRs, roadmap and user documentation. Implementation follows the milestones in [docs/roadmap.md](docs/roadmap.md); after each acceptance round [docs/features.md](docs/features.md) and [CHANGELOG.md](CHANGELOG.md) are updated.

## Design highlights

- **Stack**: Rust (axum + sqlx + utoipa) backend; React + TypeScript (Vite + TanStack Query + Tailwind CSS) frontend; REST/OpenAPI, WebSocket and SSE.
- **Two-process privilege model**: `rspanel-server` runs as an unprivileged `rspanel` user (web API, SPA, metadata, orchestration); `rspanel-agent` runs as root and executes controlled host operations over a Unix Domain Socket.
- **Storage**: embedded SQLite (WAL) by default; PostgreSQL / MySQL selectable through repository abstractions. Secrets are envelope-encrypted before storage.
- **Packaging & deployment**: systemd services; deb (Debian/Ubuntu), rpm (Fedora/RHEL family) and pacman (Arch) packages for x86_64 and arm64.
- **Extensibility**: built-in modules, declarative app-store templates, and a WASM Component Model plugin system with a controlled host ABI, manifest permissions, resource limits and signatures.
- **Documentation-driven development**: requirements, architecture, detailed design, module boundaries, protocols and ADRs come first; features, roadmap and archive are kept separate.
- **License**: MIT.

## Documentation map

See [docs/README.md](docs/README.md) for the full index.

| Goal | Entry point |
|------|-------------|
| Positioning, scope and non-goals | [docs/product-requirements.md](docs/product-requirements.md) |
| Layering, process topology, module boundaries | [docs/architecture.md](docs/architecture.md) |
| Key flows, state machines, failure handling | [docs/detailed-design.md](docs/detailed-design.md) |
| Per-module responsibilities, interfaces, acceptance | [docs/modules/README.md](docs/modules/README.md) |
| Internal/external protocols and events | [docs/protocols.md](docs/protocols.md) |
| Data model and migration strategy | [docs/data-model.md](docs/data-model.md) |
| Threat model and security constraints | [docs/security-model.md](docs/security-model.md) |
| Architecture decision records | [docs/adr/README.md](docs/adr/README.md) |
| Plan and current status | [docs/roadmap.md](docs/roadmap.md) / [docs/features.md](docs/features.md) |
| Development and testing | [docs/development.md](docs/development.md) / [docs/testing.md](docs/testing.md) |
| User guide | [English](docs/user-guide/README.md) / [简体中文](docs/user-guide/zh-CN/README.md) |

## Quick start (planned)

> The commands below describe the v0.1 target shape and are not usable until implementation lands.

```bash
# Debian / Ubuntu
sudo apt install ./rspanel_0.1.0_arm64.deb
# Fedora / RHEL family
sudo dnf install ./rspanel-0.1.0-1.aarch64.rpm
# Arch Linux
sudo pacman -U rspanel-0.1.0-1-aarch64.pkg.tar.zst

# Create the first administrator bootstrap token
sudo rspanel-ctl setup-token

# Start services
sudo systemctl enable --now rspanel-agent rspanel-server
```

Then open `http://127.0.0.1:7080` (loopback only by default; put it behind an HTTPS reverse proxy) and finish administrator setup with the token. See the [install guide](docs/user-guide/install.md) and [deployment guide](docs/deployment.md).

## Repository layout (planned)

```text
rspanel/
├── crates/                 # Rust workspace (server / agent / domain modules / storage / proto / plugin)
├── web/                    # React + TypeScript frontend
├── docs/                   # Engineering docs, ADRs, API, module design and user guides
├── packaging/              # deb / rpm / pacman, systemd units, sysusers/tmpfiles
├── scripts/                # Validation and developer helper scripts
├── Cargo.toml / Cargo.lock
├── VERSION
├── CHANGELOG.md
├── CONTRIBUTING.md
├── SECURITY.md
└── LICENSE
```

Only `docs/` and governance files exist today; code directories are created in milestone M1.

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md) and [docs/development.md](docs/development.md). Documentation is part of the code: protocol, data-model, permission, security-default or user-visible behavior changes must update docs and ADRs in the same change.

## License

[MIT](LICENSE) © 2026 DingWH03
