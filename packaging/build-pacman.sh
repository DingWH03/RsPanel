#!/usr/bin/env bash
# Build dist/rspanel-<version>-1-<arch>.pkg.tar.zst
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

ARCH="$(normalize_arch "${1:-$(uname -m)}")"
prepare_binaries "$ARCH"
if ! command -v zstd >/dev/null 2>&1; then
  echo "error: zstd is required" >&2
  exit 1
fi

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
STAGE="$WORK/rootfs"
stage_common "$STAGE"

SIZE="$(du -sb "$STAGE" | awk '{print $1}')"
NOW="$(date +%s)"
cat > "$STAGE/.PKGINFO" <<PKGINFO
pkgname = rspanel
pkgbase = rspanel
pkgver = ${VERSION}-1
pkgdesc = RsPanel server control plane, privileged agent and CLI
url = https://github.com/DingWH03/RsPanel
builddate = $NOW
packager = RsPanel Maintainers <maintainers@rspanel.dev>
size = $SIZE
arch = $ARCH
license = MIT
depend = systemd
depend = ca-certificates
depend = openssl
depend = curl
optdepend = nginx: optional web server for Sites
optdepend = docker: optional container runtime for Containers and App Store
PKGINFO

cat > "$STAGE/.INSTALL" <<'INSTALL'
post_install() {
  if command -v systemd-sysusers >/dev/null 2>&1; then
    systemd-sysusers rspanel.conf >/dev/null 2>&1 || true
  fi
  if ! getent group rspanel >/dev/null 2>&1; then
    groupadd --system rspanel || true
  fi
  if ! id rspanel >/dev/null 2>&1; then
    useradd --system --gid rspanel --home-dir /var/lib/rspanel --shell /usr/bin/nologin rspanel || true
  fi
  if command -v systemd-tmpfiles >/dev/null 2>&1; then
    systemd-tmpfiles --create rspanel.conf >/dev/null 2>&1 || true
  fi
  chown root:rspanel /run/rspanel /etc/rspanel /var/log/rspanel /var/log/rspanel/agent /var/log/rspanel/ctl 2>/dev/null || true
  chmod 0750 /run/rspanel /etc/rspanel /var/log/rspanel /var/log/rspanel/agent /var/log/rspanel/ctl 2>/dev/null || true
  chown -R rspanel:rspanel /var/lib/rspanel/server /var/lib/rspanel/plugins /var/log/rspanel/server 2>/dev/null || true
  chmod 0750 /var/log/rspanel/server 2>/dev/null || true
  chown root:root /var/lib/rspanel/agent/acme /var/www/rspanel-acme 2>/dev/null || true
  chmod 0700 /var/lib/rspanel/agent/acme 2>/dev/null || true
  chmod 0755 /var/www/rspanel-acme 2>/dev/null || true
  chown root:rspanel /etc/rspanel/server.toml 2>/dev/null || true
  chmod 0640 /etc/rspanel/server.toml 2>/dev/null || true
  chown root:root /etc/rspanel/agent.toml 2>/dev/null || true
  chmod 0600 /etc/rspanel/agent.toml 2>/dev/null || true
  if [ -d /run/systemd/system ]; then
    systemctl daemon-reload >/dev/null 2>&1 || true
    systemctl enable rspanel-agent.service rspanel-server.service >/dev/null 2>&1 || true
    systemctl restart rspanel-agent.service >/dev/null 2>&1 || systemctl start rspanel-agent.service >/dev/null 2>&1 || true
    systemctl restart rspanel-server.service >/dev/null 2>&1 || systemctl start rspanel-server.service >/dev/null 2>&1 || true
  fi
}

post_upgrade() {
  post_install
}

pre_remove() {
  if [ -d /run/systemd/system ]; then
    systemctl stop rspanel-server.service >/dev/null 2>&1 || true
    systemctl stop rspanel-agent.service >/dev/null 2>&1 || true
    systemctl disable rspanel-agent.service rspanel-server.service >/dev/null 2>&1 || true
  fi
}

post_remove() {
  if [ -d /run/systemd/system ]; then
    systemctl daemon-reload >/dev/null 2>&1 || true
  fi
}
INSTALL

mkdir -p "$DIST"
OUT="$DIST/rspanel-${VERSION}-1-${ARCH}.pkg.tar.zst"
(cd "$STAGE" && tar --owner=0 --group=0 --numeric-owner -cf - .PKGINFO .INSTALL usr etc var opt | zstd -q -T0 -10 -o "$OUT")
echo "built $OUT"
