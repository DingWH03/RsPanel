#!/usr/bin/env bash
# Verify that VERSION, optional Cargo.toml/web/package.json and CHANGELOG agree.
# Usage: ./scripts/check-version.sh [tag-name]
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
VERSION="$(tr -d '[:space:]' < "$ROOT/VERSION")"
if [[ ! "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+([.-][0-9A-Za-z.-]+)?$ ]]; then
  echo "error: invalid VERSION: $VERSION" >&2
  exit 1
fi

if [[ $# -ge 1 && -n "${1:-}" ]]; then
  TAG_VERSION="${1#v}"
  if [[ "$TAG_VERSION" != "$VERSION" ]]; then
    echo "error: tag '$1' does not match VERSION '$VERSION'" >&2
    exit 1
  fi
fi

if [[ -f "$ROOT/Cargo.toml" ]]; then
  CARGO_VERSION="$(awk '
    /^\[workspace\.package\]/ { in_section = 1; next }
    /^\[/ { in_section = 0 }
    in_section && /^version[[:space:]]*=/ {
      gsub(/"/, "", $3); print $3; exit
    }
  ' "$ROOT/Cargo.toml")"
  if [[ -z "$CARGO_VERSION" ]]; then
    echo "error: Cargo.toml is missing [workspace.package].version" >&2
    exit 1
  fi
  if [[ "$CARGO_VERSION" != "$VERSION" ]]; then
    echo "error: Cargo.toml workspace version '$CARGO_VERSION' != VERSION '$VERSION'" >&2
    exit 1
  fi
fi

if [[ -f "$ROOT/web/package.json" ]]; then
  WEB_VERSION="$(python3 - "$ROOT/web/package.json" <<'PY'
import json, sys
with open(sys.argv[1], encoding="utf-8") as fh:
    print(json.load(fh).get("version", ""))
PY
)"
  if [[ "$WEB_VERSION" != "$VERSION" ]]; then
    echo "error: web/package.json version '$WEB_VERSION' != VERSION '$VERSION'" >&2
    exit 1
  fi
fi

VERSION_RE="${VERSION//./\\.}"
if ! grep -Eq "^## (\[)?${VERSION_RE}(\])?([[:space:]]|$)" "$ROOT/CHANGELOG.md"; then
  echo "error: CHANGELOG.md is missing a section for $VERSION" >&2
  exit 1
fi
if ! "$ROOT/scripts/extract-changelog.sh" "$VERSION" >/dev/null; then
  echo "error: CHANGELOG.md section for $VERSION is empty" >&2
  exit 1
fi

echo "version check OK: $VERSION"
