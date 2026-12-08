#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"

CARGO="${CARGO:-$(command -v cargo || echo "$HOME/.cargo/bin/cargo")}"
"$CARGO" test
"$CARGO" build --locked --release --target wasm32-wasip2
mkdir -p dist
cp target/wasm32-wasip2/release/depishev_openidea_ai_completion.wasm dist/plugin.wasm
echo "built dist/plugin.wasm"
