#!/bin/sh
# tools/serve.sh — boot the viewer stack with fresh artifacts.
# Starts the watch/rebuild loop in the background (builds the release CLI
# when stale, refreshes viewer/benchy.vir) and serves viewer/ in the
# foreground. Ctrl-C stops the server; the watcher exits with it.
set -u
REPO="$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
cd "$REPO" || exit 1
export PATH="/home/dan/.cargo/bin:$PATH"
if ! command -v python3 >/dev/null 2>&1; then
  echo "serve.sh: python3 not found" >&2; exit 1
fi
python3 tools/watch_rebuild.py --interval=3 --quiet-period=8 &
WATCH_PID=$!
trap 'kill $WATCH_PID 2>/dev/null' INT TERM EXIT
python3 viewer/server.py
