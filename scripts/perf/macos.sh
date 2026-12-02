#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
if [[ "${1:-}" == --help || "${1:-}" == -h ]]; then
  echo "Run core benchmarks and measure Rust HUD presentation in a background window."
  exit 0
fi
scripts/perf/local.sh
exec node scripts/compare-hud-macos.ts target/telemetry/hud-performance --rust-only "$@"
