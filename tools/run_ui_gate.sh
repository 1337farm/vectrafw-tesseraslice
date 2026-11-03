#!/usr/bin/env bash
# UI gate — run the Playwright viewer automation against the APP-LOCAL tooling
# install in tools/playwright/ (pinned playwright@1.64.1, chromium in
# tools/playwright/browsers). Never /tmp, never a system-wide install.
#
# Usage (from repo root, viewer server already running on :8080):
#   python3 viewer/server.py &        # serves viewer/ at http://localhost:8080/
#   bash tools/run_ui_gate.sh
#
# Install (once, does everything incl. chromium libs + PrusaSlicer):
#   bash tools/install.sh
#
# Env overrides: VIEWER_URL, SHOTS_DIR, BENCHY_VIR (see ui_automation.js),
#                PW_LIBS_DIR (extra local chromium lib+font set; the repo-local
#                tools/chromium-libs from tools/install.sh is picked up automatically).
set -u
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

export NODE_PATH="$ROOT/tools/playwright/node_modules"
export PLAYWRIGHT_BROWSERS_PATH="$ROOT/tools/playwright/browsers"

# Chromium needs system libs (libatk, fontconfig, ...) plus at least one font,
# which minimal boxes lack; without fonts Skia FATALs on canvas text. Prepend a
# local lib set to LD_LIBRARY_PATH if present (caller-set LD_LIBRARY_PATH /
# FONTCONFIG_FILE always win). Layouts supported:
#   tools/chromium-libs/root/usr/lib/<arch>/... + tools/chromium-libs/fonts.conf  (tools/install.sh)
#   <dir>/usr/lib/<arch>/... + <dir>/../fonts.conf                                 (PW_LIBS_DIR override)
add_libdir() {
  local base="$1" d
  for d in "$base"/root/usr/lib/*/ "$base"/root/usr/lib "$base"/usr/lib/*/ "$base"/usr/lib; do
    [ -d "$d" ] || continue
    case ":${LD_LIBRARY_PATH:-}:" in
      *":$d:"*) ;;
      *) LD_LIBRARY_PATH="$d${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" ;;
    esac
  done
  export LD_LIBRARY_PATH
  if [ -z "${FONTCONFIG_FILE:-}" ]; then
    if [ -f "$base/fonts.conf" ]; then
      export FONTCONFIG_FILE="$base/fonts.conf"
    elif [ -f "$base/root/etc/fonts/fonts.conf" ]; then
      export FONTCONFIG_FILE="$base/root/etc/fonts/fonts.conf"
    fi
  fi
}
[ -d "$ROOT/tools/chromium-libs" ] && add_libdir "$ROOT/tools/chromium-libs"
if [ -n "${PW_LIBS_DIR:-}" ] && [ -d "${PW_LIBS_DIR:-}" ]; then add_libdir "$PW_LIBS_DIR"; fi

exec node viewer/tests/ui_automation.js "$@"
