#!/usr/bin/env bash
# Validate that release artifacts exist and are non-empty.
# Usage: ./scripts/check-release-assets.sh <dist-dir>
set -euo pipefail

DIST="${1:-dist}"
if [[ ! -d "$DIST" ]]; then
  echo "error: artifact directory '$DIST' not found" >&2
  exit 1
fi

mapfile -d '' files < <(find "$DIST" -type f -print0 | sort -z)
if [[ ${#files[@]} -eq 0 ]]; then
  echo "error: no release artifacts found in '$DIST'" >&2
  exit 1
fi

for f in "${files[@]}"; do
  if [[ ! -s "$f" ]]; then
    echo "error: empty artifact: $f" >&2
    exit 1
  fi
done

# Once packaging exists (M5+) the release set must include the three supported
# package families for each built architecture.
for pattern in '*.deb' '*.rpm' '*.pkg.tar.zst'; do
  shopt -s nullglob
  matches=("$DIST"/$pattern)
  shopt -u nullglob
  if [[ ${#matches[@]} -eq 0 ]]; then
    echo "error: missing release artifact matching '$pattern' in '$DIST'" >&2
    exit 1
  fi
done

echo "release assets OK (${#files[@]} file(s) in '$DIST')"
