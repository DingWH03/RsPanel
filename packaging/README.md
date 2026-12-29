# packaging/

Packaging assets for **RsPanel** (planned, implemented from milestone M5).

Expected contents (created during M5):

```text
packaging/
├── build-deb.sh        # build rspanel_<version>_<arch>.deb
├── build-rpm.sh        # build rspanel-<version>-<rel>.<arch>.rpm
├── build-pacman.sh     # build rspanel-<version>-<rel>-<arch>.pkg.tar.zst
├── agent/              # agent-only package templates for remote hosts
├── systemd/            # rspanel-agent.service, rspanel-server.service
├── sysusers/           # rspanel system user/group
├── tmpfiles/           # /run/rspanel 0750 root:rspanel, /var/lib/rspanel dirs
└── README.md
```

- Output artifacts go to `dist/` and are consumed by `.github/workflows/reusable-build.yml`.
- Target package formats: `.deb` (Debian/Ubuntu), `.rpm` (Fedora/RHEL family), `.pkg.tar.zst` (Arch); architectures x86_64 and aarch64.
- Packaging scripts must be safe to run non-interactively in CI and preserve existing `/etc/rspanel/*.toml` on upgrade.
- `/run/rspanel` is created by tmpfiles (`0750 root:rspanel`); the socket itself is created by `rspanel-agent` with mode `0660 root:rspanel`.
- Systemd installation enables and starts `rspanel-agent` and `rspanel-server`; before the first-run setup token is generated the server stays in a safe uninitialized waiting state.

See [../docs/release-process.md](../docs/release-process.md) and [../docs/deployment.md](../docs/deployment.md).
