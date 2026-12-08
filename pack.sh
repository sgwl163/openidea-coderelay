#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"

# Requires the openidea-plugin tool:
#   cargo install --locked --git https://github.com/l0ng-ai/openidea \
#     --tag v0.1.55 ide-host --bin openidea-plugin
#
# The publisher must match the plugin id prefix (`localdev`).
KEY="${1:-localdev.key}"
TOOL="${OPENIDEA_PLUGIN:-$(command -v openidea-plugin || echo "$HOME/.cargo/bin/openidea-plugin")}"

if ! [ -x "$TOOL" ] && ! command -v "$TOOL" >/dev/null 2>&1; then
  echo "openidea-plugin is not installed; see the comment at the top of this script" >&2
  exit 1
fi
if [ ! -f "$KEY" ]; then
  echo "no signing key at $KEY; create one with:" >&2
  echo "  $TOOL keygen $KEY" >&2
  exit 1
fi

./build.sh
"$TOOL" check .
"$TOOL" pack . --key "$KEY" --publisher localdev
