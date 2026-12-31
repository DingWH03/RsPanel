#!/usr/bin/env bash
# Cross-distribution / architecture package E2E in a privileged systemd container.
# Usage: ./scripts/distro-e2e.sh <docker-image> <deb|rpm|pacman> <x86_64|aarch64> [dist-dir]
# Requires Docker on the host and matching native architecture (no emulation).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
IMAGE="${1:-}"
FAMILY="${2:-}"
ARCH="${3:-}"
DIST_DIR="${4:-$ROOT/dist}"
if [[ -z "$IMAGE" || -z "$FAMILY" || -z "$ARCH" ]]; then
  echo "usage: $0 <docker-image> <deb|rpm|pacman> <x86_64|aarch64> [dist-dir]" >&2
  exit 2
fi

HOST_ARCH="$(uname -m)"
case "$HOST_ARCH" in
  x86_64|amd64) HOST_ARCH="x86_64" ;;
  aarch64|arm64) HOST_ARCH="aarch64" ;;
esac
if [[ "$HOST_ARCH" != "$ARCH" ]]; then
  echo "error: host architecture $HOST_ARCH cannot run native $ARCH package E2E" >&2
  exit 2
fi

case "$ARCH" in
  x86_64) DEB_ARCH="amd64" ;;
  aarch64) DEB_ARCH="arm64" ;;
  *) echo "error: unsupported architecture: $ARCH" >&2; exit 2 ;;
esac

shopt -s nullglob
case "$FAMILY" in
  deb) PACKAGES=("$DIST_DIR"/rspanel_*_"${DEB_ARCH}".deb) ;;
  rpm) PACKAGES=("$DIST_DIR"/rspanel-*.${ARCH}.rpm) ;;
  pacman) PACKAGES=("$DIST_DIR"/rspanel-*-${ARCH}.pkg.tar.zst) ;;
  *) echo "error: unknown package family: $FAMILY" >&2; exit 2 ;;
esac
shopt -u nullglob
if [[ ${#PACKAGES[@]} -eq 0 ]]; then
  echo "error: no $FAMILY package for $ARCH found in $DIST_DIR" >&2
  ls -la "$DIST_DIR" >&2 || true
  exit 1
fi
PACKAGE="${PACKAGES[0]}"
PACKAGE_NAME="$(basename "$PACKAGE")"
echo "distro-e2e: image=$IMAGE family=$FAMILY arch=$ARCH package=$PACKAGE_NAME"

if [[ "$IMAGE" == "archlinuxarm-rootfs" ]]; then
  if [[ "$ARCH" != "aarch64" ]]; then
    echo "error: archlinuxarm-rootfs is only supported for aarch64" >&2
    exit 2
  fi
  LOCAL_IMAGE="rspanel-e2e-archlinuxarm:local"
  IMPORTED_LOCAL_IMAGE=1
  if ! docker image inspect "$LOCAL_IMAGE" >/dev/null 2>&1; then
    echo "distro-e2e: preparing Arch Linux ARM rootfs image"
    ROOTFS_ARCHIVE="$(mktemp /tmp/rspanel-archlinuxarm-XXXXXX.tar.gz)"
    if ! curl -fsSL --retry 3 --retry-delay 2 http://os.archlinuxarm.org/os/ArchLinuxARM-aarch64-latest.tar.gz -o "$ROOTFS_ARCHIVE"; then
      rm -f "$ROOTFS_ARCHIVE"
      exit 1
    fi
    docker import "$ROOTFS_ARCHIVE" "$LOCAL_IMAGE" >/dev/null
    rm -f "$ROOTFS_ARCHIVE"
  fi
  IMAGE="$LOCAL_IMAGE"
fi

IMPORTED_LOCAL_IMAGE="${IMPORTED_LOCAL_IMAGE:-0}"
CONTAINER="rspanel-e2e-${FAMILY}-$$"
cleanup() {
  docker rm -f "$CONTAINER" >/dev/null 2>&1 || true
}
trap cleanup EXIT

case "$FAMILY" in
  deb)
    BOOTSTRAP='export DEBIAN_FRONTEND=noninteractive; apt-get update -qq; apt-get install -y -qq systemd systemd-sysv dbus python3 git curl ca-certificates openssl >/dev/null; rm -f /usr/sbin/policy-rc.d'
    INSTALL_CMD="dpkg -i /artifacts/$PACKAGE_NAME"
    REINSTALL_CMD="dpkg -i /artifacts/$PACKAGE_NAME"
    ;;
  rpm)
    BOOTSTRAP='dnf install -y -q systemd python3 git curl ca-certificates openssl >/dev/null'
    INSTALL_CMD="dnf install -y -q /artifacts/$PACKAGE_NAME"
    REINSTALL_CMD="rpm -Uvh --replacepkgs --nosignature --nodigest /artifacts/$PACKAGE_NAME"
    ;;
  pacman)
    BOOTSTRAP='pacman-key --init >/dev/null 2>&1 || true; pacman-key --populate archlinuxarm >/dev/null 2>&1 || true; pacman -Syu --noconfirm --needed systemd python git curl ca-certificates openssl >/dev/null'
    INSTALL_CMD="pacman -U --noconfirm /artifacts/$PACKAGE_NAME"
    REINSTALL_CMD="pacman -U --noconfirm /artifacts/$PACKAGE_NAME"
    ;;
esac

if [[ "$IMPORTED_LOCAL_IMAGE" == "0" ]]; then
  docker pull -q "$IMAGE" >/dev/null
fi
docker run -d --name "$CONTAINER" \
  --hostname rspanel-e2e \
  --privileged --cgroupns=host \
  -v /sys/fs/cgroup:/sys/fs/cgroup:rw \
  -v "$ROOT:/workspace:ro" \
  -v "$(cd "$DIST_DIR" && pwd):/artifacts:ro" \
  --tmpfs /run --tmpfs /tmp \
  "$IMAGE" /bin/bash -lc "$BOOTSTRAP; test -s /etc/machine-id || systemd-machine-id-setup >/dev/null 2>&1 || true; exec /usr/lib/systemd/systemd" >/dev/null

cleanup_on_error() {
  local rc=$?
  if [[ $rc -ne 0 ]]; then
    echo "distro-e2e: FAILED on $IMAGE ($FAMILY/$ARCH), rc=$rc" >&2
    if docker ps -a --format '{{.Names}}' | grep -qx "$CONTAINER"; then
      docker exec "$CONTAINER" /bin/bash -lc '
        systemctl --no-pager --full status rspanel-agent.service rspanel-server.service || true
        journalctl --no-pager -u rspanel-agent.service -u rspanel-server.service -n 100 || true
      ' >&2 || true
      docker logs "$CONTAINER" >&2 || true
    fi
  fi
  cleanup
  exit $rc
}
trap cleanup_on_error EXIT

echo "distro-e2e: waiting for systemd boot in $CONTAINER"
docker exec "$CONTAINER" /bin/bash -lc '
  for _ in $(seq 1 90); do
    state="$(systemctl is-system-running 2>/dev/null || true)"
    case "$state" in running|degraded) exit 0 ;; esac
    sleep 1
  done
  echo "systemd did not become ready: $(systemctl is-system-running 2>&1 || true)" >&2
  exit 1
'

echo "distro-e2e: installing $PACKAGE_NAME"
docker exec "$CONTAINER" /bin/bash -lc "$INSTALL_CMD"
docker exec "$CONTAINER" /bin/bash -lc '
  set -euo pipefail
  systemctl start rspanel-agent.service rspanel-server.service || true
  for _ in $(seq 1 60); do
    if curl -fsS http://127.0.0.1:7080/healthz >/dev/null 2>&1; then break; fi
    sleep 1
  done
  mkdir -p /etc/systemd/system/rspanel-server.service.d
  printf "[Service]\nEnvironment=RSPANEL_APPSTORE_ALLOW_LOCAL=1\n" > /etc/systemd/system/rspanel-server.service.d/appstore-local.conf
  systemctl daemon-reload
  systemctl restart rspanel-agent.service rspanel-server.service
  systemctl is-enabled --quiet rspanel-agent.service rspanel-server.service
  systemctl is-active --quiet rspanel-agent.service rspanel-server.service
  for _ in $(seq 1 90); do
    if curl -fsS http://127.0.0.1:7080/healthz >/dev/null 2>&1; then exit 0; fi
    sleep 1
  done
  echo "healthz did not become ready after install" >&2
  exit 1
'

echo "distro-e2e: running smoke test"
docker exec "$CONTAINER" /bin/bash -lc '
  set -euo pipefail
  export RSPANEL_SMOKE_EXAMPLE_PLUGIN=/workspace/examples/plugins/hello/dist/com.example.hello-1.0.0.rspanel-plugin
  bash /workspace/scripts/smoke.sh
'

echo "distro-e2e: re-installing package and checking upgrade/restart"
docker exec "$CONTAINER" /bin/bash -lc "$REINSTALL_CMD"
docker exec "$CONTAINER" /bin/bash -lc '
  systemctl restart rspanel-agent.service rspanel-server.service
  for _ in $(seq 1 30); do
    if curl -fsS http://127.0.0.1:7080/readyz >/dev/null 2>&1; then exit 0; fi
    sleep 1
  done
  echo "readyz did not recover after package reinstall" >&2
  exit 1
'
echo "distro-e2e: PASS $IMAGE ($FAMILY/$ARCH)"
