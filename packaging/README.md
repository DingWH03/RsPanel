# packaging/

Packaging assets for **RsPanel** (implemented in v0.1.0 baseline).

```text
packaging/
├── common.sh           # shared build/staging helpers
├── build-deb.sh        # build dist/rspanel_<version>_<deb-arch>.deb
├── build-rpm.sh        # build dist/rspanel-<version>-1.<arch>.rpm
├── build-pacman.sh     # build dist/rspanel-<version>-1-<arch>.pkg.tar.zst
├── systemd/            # rspanel-agent.service, rspanel-server.service
├── sysusers/           # rspanel system user/group
├── tmpfiles/           # /run/rspanel, /var/lib/rspanel, /etc/rspanel, /opt/rspanel
└── README.md
```

- Output artifacts go to `dist/` and are consumed by `.github/workflows/reusable-build.yml`; Release additionally runs cross-distro/architecture install + smoke E2E in systemd containers via `scripts/distro-e2e.sh`.
- Target package formats: `.deb` (Debian/Ubuntu), `.rpm` (Fedora/RHEL family), `.pkg.tar.zst` (Arch); architectures `x86_64` (`amd64` in deb) and `aarch64` (`arm64` in deb).
- Scripts accept an optional architecture argument (`x86_64` or `aarch64`, defaults to `uname -m`). Cross packaging is rejected; run on a matching host/runner.
- Scripts build the web frontend (`pnpm install --frozen-lockfile && pnpm build`) and the three release binaries (`cargo build --release --locked`). Packaging tools: `dpkg-dev` for deb, `rpm`/`rpmbuild` for rpm, `zstd` for pacman. CI builds packages inside `rust:1-bookworm` (Debian 12 glibc 2.36) for compatibility with Debian 12 and newer distributions.
- Packaging preserves existing `/etc/rspanel/*.toml` on upgrade (`conffiles` / `%config(noreplace)` / Arch `.INSTALL` backup handling).
- `/run/rspanel` is created by tmpfiles (`0750 root:rspanel`); the socket itself is created by `rspanel-agent` with mode `0660 root:rspanel`. The agent runs as root; `rspanel-server` runs as unprivileged `rspanel`.
- Systemd installation enables and starts `rspanel-agent` and `rspanel-server`; before the first-run setup token is generated the server stays in a safe uninitialized waiting state.
- Docker and Nginx are optional: packages only `Suggests` / `optdepend` them, and the panel installs/enables them on demand through the whitelisted `components.install` Job.

Example:

```bash
./packaging/build-deb.sh aarch64
./packaging/build-rpm.sh aarch64
./packaging/build-pacman.sh aarch64
./scripts/check-release-assets.sh dist
```

See [../docs/release-process.md](../docs/release-process.md), [../docs/deployment.md](../docs/deployment.md) and [../docs/user-guide/install.md](../docs/user-guide/install.md).
