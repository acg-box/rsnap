#!/usr/bin/env bash
set -euo pipefail
root="$(cd -- "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"
if [[ "${1:-}" == --help || "${1:-}" == -h ]]; then
  echo "Usage: scripts/smoke/macos.sh [APP]. Check capture edges, annotations, scrolling, and Liquid Glass."
  exit 0
fi
app="${1:-}"
if [[ -z "$app" ]]; then
  app="$(scripts/build_and_run.sh smoke | tail -n 1)"
fi
probe="$(scripts/smoke/lib/desktop-probe.sh path)"
python3 scripts/smoke/native-glass-window-macos.py
exec python3 scripts/smoke/lib/desktop_session.py bash -eu -c '
  python3 scripts/smoke/native-drag-edges-macos.py "$1" --probe "$2"
  python3 scripts/smoke/native-edit-scroll-macos.py "$1" --probe "$2"
' rsnap-smoke "$app" "$probe"
