#!/usr/bin/env bash
# Build dist/rspanel-<version>-1.<arch>.rpm
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/common.sh"

ARCH="$(normalize_arch "${1:-$(uname -m)}")"
prepare_binaries "$ARCH"
if ! command -v rpmbuild >/dev/null 2>&1; then
  echo "error: rpmbuild is required (install rpm-build / rpm)" >&2
  exit 1
fi

TOP="$(mktemp -d)"
trap 'rm -rf "$TOP"' EXIT
mkdir -p "$TOP"/{BUILD,RPMS,SOURCES,SPECS,SRPMS} "$TOP/stage"
stage_common "$TOP/stage"

cat > "$TOP/SPECS/rspanel.spec" <<SPEC
%global debug_package %{nil}
%global __strip /bin/true
%global _build_id_note 0
Name: rspanel
Version: $VERSION
Release: 1
Summary: RsPanel server control plane, privileged agent and CLI
License: MIT
URL: https://github.com/DingWH03/RsPanel
AutoReqProv: no
Requires: systemd
Requires: ca-certificates
Requires: openssl
Requires: curl
Suggests: nginx
Suggests: docker

%description
RsPanel is a modern Linux server management panel with a non-privileged
control plane (rspanel-server) and a local privileged agent (rspanel-agent)
communicating over a Unix domain socket.

%install
cp -a $TOP/stage/. %{buildroot}/

%pre
if ! getent group rspanel >/dev/null 2>&1; then
  groupadd --system rspanel || true
fi
if ! id rspanel >/dev/null 2>&1; then
  useradd --system --gid rspanel --home-dir /var/lib/rspanel --shell /sbin/nologin rspanel || true
fi

%post
$POSTINST_BODY

%preun
if [ \$1 -eq 0 ]; then
  if [ -d /run/systemd/system ]; then
    systemctl stop rspanel-server.service >/dev/null 2>&1 || true
    systemctl stop rspanel-agent.service >/dev/null 2>&1 || true
    systemctl disable rspanel-agent.service rspanel-server.service >/dev/null 2>&1 || true
  fi
fi

%postun
if [ -d /run/systemd/system ]; then
  systemctl daemon-reload >/dev/null 2>&1 || true
fi

%files
%attr(0755,root,root) /usr/bin/rspanel-agent
%attr(0755,root,root) /usr/bin/rspanel-server
%attr(0755,root,root) /usr/bin/rspanel-ctl
%attr(0644,root,root) /usr/lib/systemd/system/rspanel-agent.service
%attr(0644,root,root) /usr/lib/systemd/system/rspanel-server.service
%attr(0644,root,root) /usr/lib/sysusers.d/rspanel.conf
%attr(0644,root,root) /usr/lib/tmpfiles.d/rspanel.conf
%config(noreplace) %attr(0640,root,rspanel) /etc/rspanel/server.toml
%config(noreplace) %attr(0600,root,root) /etc/rspanel/agent.toml
%dir %attr(0750,root,rspanel) /etc/rspanel
%dir %attr(0750,root,rspanel) /etc/rspanel/certs
%dir %attr(0750,root,rspanel) /var/lib/rspanel
%dir %attr(0750,rspanel,rspanel) /var/lib/rspanel/server
%dir %attr(0750,rspanel,rspanel) /var/lib/rspanel/plugins
%dir %attr(0700,root,root) /var/lib/rspanel/agent
%dir %attr(0700,root,root) /var/lib/rspanel/agent/pending
%dir %attr(0700,root,root) /var/lib/rspanel/agent/security
%dir %attr(0700,root,root) /var/lib/rspanel/agent/acme
%dir %attr(0755,root,root) /var/www/rspanel-acme
%dir %attr(0750,root,rspanel) /var/log/rspanel
%dir %attr(0750,rspanel,rspanel) /var/log/rspanel/server
%dir %attr(0750,root,rspanel) /var/log/rspanel/agent
%dir %attr(0750,root,rspanel) /var/log/rspanel/ctl
%dir %attr(0755,root,root) /opt/rspanel
%dir %attr(0750,root,rspanel) /opt/rspanel/stacks
SPEC

rpmbuild --define "_topdir $TOP" --target "$ARCH" -bb "$TOP/SPECS/rspanel.spec" >/dev/null
mkdir -p "$DIST"
OUT="$DIST/rspanel-${VERSION}-1.${ARCH}.rpm"
cp "$TOP/RPMS/$ARCH/rspanel-${VERSION}-1.${ARCH}.rpm" "$OUT"
echo "built $OUT"
