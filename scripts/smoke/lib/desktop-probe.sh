#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "$0")/../../.." && pwd)"
cd "$root"
cargo build --quiet --locked -p rsnap --example desktop_probe
target="$(cargo metadata --no-deps --format-version 1 | python3 -c 'import json,sys;print(json.load(sys.stdin)["target_directory"])')"
if [[ "${1:-}" == path ]]; then printf '%s\n' "$target/debug/examples/desktop_probe"; exit; fi
exec "$target/debug/examples/desktop_probe" "$@"
