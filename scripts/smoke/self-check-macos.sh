#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
if [[ "${1:-}" == --help || "${1:-}" == -h ]]; then
  echo "Check desktop availability, input monitoring, and screen capture access."
  exit 0
fi
python3 scripts/smoke/lib/session-unlocked.py
python3 scripts/smoke/lib/desktop_session.py true
scripts/smoke/lib/desktop-probe.sh check-display
