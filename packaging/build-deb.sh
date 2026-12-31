#!/usr/bin/env bash
# Build dist/rspanel_<version>_<deb-arch>.deb
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

ARCH="$(normalize_arch "${1:-$(uname -m)}")"
DEB_ARCH="$(deb_arch "$ARCH")"
prepare_binaries "$ARCH"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
STAGE="$WORK/rspanel_$VERSION-$DEB_ARCH"
mkdir -p "$STAGE/DEBIAN"
stage_common "$STAGE"

INSTALLED_SIZE="$(du -sk "$STAGE" | awk '{print $1}')"
cat > "$STAGE/DEBIAN/control" <<CONTROL
Package: rspanel
Version: $VERSION
Section: admin
Priority: optional
Architecture: $DEB_ARCH
Maintainer: RsPanel Maintainers <maintainers@rspanel.dev>
Installed-Size: $INSTALLED_SIZE
Depends: systemd, ca-certificates, openssl, curl
Suggests: nginx, docker.io
Homepage: https://github.com/DingWH03/RsPanel
Description: RsPanel server control plane, privileged agent and CLI
 RsPanel is a modern Linux server management panel with a non-privileged
 control plane (rspanel-server) and a local privileged agent (rspanel-agent)
 communicating over a Unix domain socket.
CONTROL

cat > "$STAGE/DEBIAN/conffiles" <<'CONFFILES'
/etc/rspanel/server.toml
/etc/rspanel/agent.toml
CONFFILES

{
  echo '#!/bin/sh'
  printf '%s\n' "$POSTINST_BODY"
} > "$STAGE/DEBIAN/postinst"
cat > "$STAGE/DEBIAN/prerm" <<'PRERM'
#!/bin/sh
set -e
if [ "$1" = "remove" ] || [ "$1" = "deconfigure" ]; then
  if [ -d /run/systemd/system ]; then
    systemctl stop rspanel-server.service >/dev/null 2>&1 || true
    systemctl stop rspanel-agent.service >/dev/null 2>&1 || true
    systemctl disable rspanel-agent.service rspanel-server.service >/dev/null 2>&1 || true
  fi
fi
PRERM
cat > "$STAGE/DEBIAN/postrm" <<'POSTRM'
#!/bin/sh
set -e
if [ -d /run/systemd/system ]; then
  systemctl daemon-reload >/dev/null 2>&1 || true
fi
exit 0
POSTRM
chmod 0755 "$STAGE/DEBIAN/postinst" "$STAGE/DEBIAN/prerm" "$STAGE/DEBIAN/postrm"

(cd "$STAGE" && find usr etc var opt -type f ! -path 'etc/rspanel/server.toml' ! -path 'etc/rspanel/agent.toml' -print0 | sort -z | xargs -0 md5sum > DEBIAN/md5sums)

mkdir -p "$DIST"
OUT="$DIST/rspanel_${VERSION}_${DEB_ARCH}.deb"
dpkg-deb --build --root-owner-group "$STAGE" "$OUT" >/dev/null
echo "built $OUT"
