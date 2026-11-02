#!/usr/bin/env bash
# UI gate — run the Playwright viewer automation against the APP-LOCAL tooling
# install in tools/playwright/ (pinned playwright@1.64.1, chromium in
# tools/playwright/browsers). Never /tmp, never a system-wide install.
#
# Usage (from repo root, viewer server already running on :8080):
#   python3 viewer/server.py &        # serves viewer/ at http://localhost:8080/
#   bash tools/run_ui_gate.sh
#
# Install (once):
#   npm --prefix tools/playwright install
#   PLAYWRIGHT_BROWSERS_PATH=$PWD/tools/playwright/browsers \
#     npx --prefix tools/playwright playwright install chromium
#
# Env overrides: VIEWER_URL, SHOTS_DIR, BENCHY_VIR (see ui_automation.js),
#                PW_LIBS_DIR (local chromium lib+font set, see below).
set -u
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

export NODE_PATH="$ROOT/tools/playwright/node_modules"
export PLAYWRIGHT_BROWSERS_PATH="$ROOT/tools/playwright/browsers"

# Chromium needs system libs (libatk, fontconfig, ...) plus at least one font,
# which minimal boxes lack; without fonts Skia FATALs on canvas text. If a
# local lib set is present, prepend it to LD_LIBRARY_PATH (a caller-set
# LD_LIBRARY_PATH / FONTCONFIG_FILE always wins). Default PW_LIBS_DIR points at
# the known-good local set on this machine; override with PW_LIBS_DIR=...
# (or PW_LIBS_DIR= to disable).
PW_LIBS_DIR="${PW_LIBS_DIR-/home/fff/pw/pwlibs}"
if [ -n "$PW_LIBS_DIR" ] && [ -d "$PW_LIBS_DIR" ]; then
  for _d in "$PW_LIBS_DIR"/usr/lib/*/ "$PW_LIBS_DIR"/usr/lib; do
    [ -d "$_d" ] || continue
    case ":${LD_LIBRARY_PATH:-}:" in
      *":$_d:"*) ;; # already present
      *) LD_LIBRARY_PATH="$_d${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" ;;
    esac
  done
  export LD_LIBRARY_PATH
  if [ -z "${FONTCONFIG_FILE:-}" ] && [ -f "$PW_LIBS_DIR/../fonts.conf" ]; then
    export FONTCONFIG_FILE="$PW_LIBS_DIR/../fonts.conf"
  fi
fi

exec node viewer/tests/ui_automation.js "$@"
