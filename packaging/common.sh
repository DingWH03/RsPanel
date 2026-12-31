#!/usr/bin/env bash
# Shared helpers for RsPanel package build scripts.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="$(tr -d '[:space:]' < "$ROOT/VERSION")"
DIST="$ROOT/dist"

normalize_arch() {
  local raw="${1:-$(uname -m)}"
  case "$raw" in
    x86_64|amd64) echo "x86_64" ;;
    aarch64|arm64) echo "aarch64" ;;
    *) echo "error: unsupported architecture: $raw" >&2; exit 1 ;;
  esac
}

deb_arch() { case "$1" in x86_64) echo amd64 ;; aarch64) echo arm64 ;; esac; }
rpm_arch() { echo "$1"; }

prepare_binaries() {
  local arch="$1"
  local host_arch
  host_arch="$(normalize_arch)"
  if [[ "$arch" != "$host_arch" ]]; then
    echo "error: cross packaging is not supported (host=$host_arch requested=$arch)" >&2
    exit 1
  fi
  export PATH="$HOME/.local/bin:$PATH"
  if [[ -f "$ROOT/web/package.json" ]]; then
    local needs_web=0
    if [[ ! -f "$ROOT/web/dist/index.html" ]]; then
      needs_web=1
    elif find "$ROOT/web/src" "$ROOT/web/index.html" "$ROOT/web/package.json" "$ROOT/web/vite.config.ts" \
      -newer "$ROOT/web/dist/index.html" -print -quit 2>/dev/null | grep -q .; then
      needs_web=1
    fi
    if [[ "$needs_web" -eq 1 ]]; then
      if ! command -v pnpm >/dev/null 2>&1; then
        echo "error: pnpm is required to build the web frontend" >&2
        exit 1
      fi
      (cd "$ROOT/web" && pnpm install --frozen-lockfile --silent && pnpm build >/dev/null)
    else
      echo "web/dist is up to date; skipping frontend build"
    fi
  fi
  (cd "$ROOT" && cargo build --release --locked --bin rspanel-agent --bin rspanel-server --bin rspanel-ctl)
}

release_bin() {
  local name="$1"
  local target_dir="${CARGO_TARGET_DIR:-$ROOT/target}"
  if [[ "$target_dir" != /* ]]; then
    target_dir="$ROOT/$target_dir"
  fi
  printf '%s/release/%s\n' "$target_dir" "$name"
}

stage_common() {
  local stage="$1"
  mkdir -p "$stage/usr/bin" \
    "$stage/usr/lib/systemd/system" \
    "$stage/usr/lib/sysusers.d" \
    "$stage/usr/lib/tmpfiles.d" \
    "$stage/etc/rspanel/certs" \
    "$stage/var/lib/rspanel/server" \
    "$stage/var/lib/rspanel/plugins" \
    "$stage/var/lib/rspanel/agent" \
    "$stage/var/lib/rspanel/agent/pending" \
    "$stage/var/lib/rspanel/agent/security" \
    "$stage/var/lib/rspanel/agent/acme" \
    "$stage/var/www/rspanel-acme" \
    "$stage/var/log/rspanel/server" \
    "$stage/var/log/rspanel/agent" \
    "$stage/var/log/rspanel/ctl" \
    "$stage/opt/rspanel/stacks"
  install -m 0755 "$(release_bin rspanel-agent)" "$stage/usr/bin/rspanel-agent"
  install -m 0755 "$(release_bin rspanel-server)" "$stage/usr/bin/rspanel-server"
  install -m 0755 "$(release_bin rspanel-ctl)" "$stage/usr/bin/rspanel-ctl"
  install -m 0644 "$ROOT/packaging/systemd/rspanel-agent.service" "$stage/usr/lib/systemd/system/rspanel-agent.service"
  install -m 0644 "$ROOT/packaging/systemd/rspanel-server.service" "$stage/usr/lib/systemd/system/rspanel-server.service"
  install -m 0644 "$ROOT/packaging/sysusers/rspanel.conf" "$stage/usr/lib/sysusers.d/rspanel.conf"
  install -m 0644 "$ROOT/packaging/tmpfiles/rspanel.conf" "$stage/usr/lib/tmpfiles.d/rspanel.conf"
  install -m 0640 "$ROOT/config/server.toml.example" "$stage/etc/rspanel/server.toml"
  install -m 0600 "$ROOT/config/agent.toml.example" "$stage/etc/rspanel/agent.toml"
}

POSTINST_BODY='set -e
if command -v systemd-sysusers >/dev/null 2>&1; then
  systemd-sysusers rspanel.conf >/dev/null 2>&1 || true
fi
if ! getent group rspanel >/dev/null 2>&1; then
  groupadd --system rspanel || true
fi
if ! id rspanel >/dev/null 2>&1; then
  useradd --system --gid rspanel --home-dir /var/lib/rspanel --shell /usr/sbin/nologin rspanel || true
fi
if command -v systemd-tmpfiles >/dev/null 2>&1; then
  systemd-tmpfiles --create rspanel.conf >/dev/null 2>&1 || true
fi
for d in /run/rspanel /var/lib/rspanel /var/lib/rspanel/server /var/lib/rspanel/plugins /var/lib/rspanel/agent /var/lib/rspanel/agent/pending /var/lib/rspanel/agent/security /var/lib/rspanel/agent/acme /etc/rspanel /etc/rspanel/certs /opt/rspanel /opt/rspanel/stacks /var/www/rspanel-acme /var/log/rspanel /var/log/rspanel/server /var/log/rspanel/agent /var/log/rspanel/ctl; do
  install -d "$d"
done
chown root:rspanel /run/rspanel /etc/rspanel /var/log/rspanel /var/log/rspanel/agent /var/log/rspanel/ctl
chmod 0750 /run/rspanel /etc/rspanel /var/log/rspanel /var/log/rspanel/agent /var/log/rspanel/ctl
chown -R rspanel:rspanel /var/lib/rspanel/server /var/lib/rspanel/plugins /var/log/rspanel/server
chmod 0750 /var/lib/rspanel /var/lib/rspanel/server /var/lib/rspanel/plugins /var/log/rspanel/server
chown -R root:root /var/lib/rspanel/agent
chmod 0700 /var/lib/rspanel/agent /var/lib/rspanel/agent/pending /var/lib/rspanel/agent/security /var/lib/rspanel/agent/acme
chown root:root /var/www/rspanel-acme
chmod 0755 /var/www/rspanel-acme
chown root:rspanel /etc/rspanel/server.toml || true
chmod 0640 /etc/rspanel/server.toml || true
chown root:root /etc/rspanel/agent.toml || true
chmod 0600 /etc/rspanel/agent.toml || true
if [ -d /run/systemd/system ]; then
  systemctl daemon-reload >/dev/null 2>&1 || true
  systemctl enable rspanel-agent.service rspanel-server.service >/dev/null 2>&1 || true
  systemctl restart rspanel-agent.service >/dev/null 2>&1 || systemctl start rspanel-agent.service >/dev/null 2>&1 || true
  systemctl restart rspanel-server.service >/dev/null 2>&1 || systemctl start rspanel-server.service >/dev/null 2>&1 || true
fi'
