#!/usr/bin/env bash
# Build the example WASM plugin and package it as .rspanel-plugin.
# Optional: PLUGIN_SIGNING_KEY=/path/to/key signs the package (rspanel-ctl plugin keygen).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
EXAMPLE="$ROOT/examples/plugins/hello"
TARGET_DIR="${PLUGIN_EXAMPLE_TARGET_DIR:-$ROOT/target/plugin-example}"

cargo build --locked --manifest-path "$EXAMPLE/Cargo.toml" --release --target wasm32-wasip2 \
  --target-dir "$TARGET_DIR"
cp "$TARGET_DIR/wasm32-wasip2/release/rspanel_plugin_hello.wasm" "$EXAMPLE/plugin.wasm"
mkdir -p "$EXAMPLE/dist"
OUT="$EXAMPLE/dist/com.example.hello-1.0.0.rspanel-plugin"
if [ -n "${PLUGIN_SIGNING_KEY:-}" ]; then
  cargo run --quiet --locked --manifest-path "$ROOT/Cargo.toml" -p rspanel-ctl -- \
    plugin pack --dir "$EXAMPLE" --out "$OUT" --key "$PLUGIN_SIGNING_KEY"
else
  cargo run --quiet --locked --manifest-path "$ROOT/Cargo.toml" -p rspanel-ctl -- \
    plugin pack --dir "$EXAMPLE" --out "$OUT"
fi
echo "built $OUT"
