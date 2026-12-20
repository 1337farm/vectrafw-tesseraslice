#!/bin/sh
# Fetch latest `origin/main`, rebuild only what changed or is stale (WASM viewer / CLI),
# and run (or auto-restart) `tools/serve.py`.
#
# Usage:
#   sh scripts/update-and-run.sh                  # pull, rebuild if needed, run serve.py
#   sh scripts/update-and-run.sh --watch [SECS]   # run serve.py & auto-poll origin/main (default 15s)
#   sh scripts/update-and-run.sh --no-run         # pull & rebuild only, do not start server
#   sh scripts/update-and-run.sh --port 8081      # custom port (default 8081)
#   sh scripts/update-and-run.sh --stash          # auto-stash dirty working tree before pulling
set -eu

REPO="$(cd "$(dirname "$0")/.." && pwd)"
export PATH="$HOME/.cargo/bin:/home/dan/.cargo/bin:$PATH"
cd "$REPO"

BRANCH="main"
PORT="8081"
WATCH=0
INTERVAL=15
NO_RUN=0
AUTO_STASH=0

usage() {
  cat << 'USAGE'
Usage: sh scripts/update-and-run.sh [OPTIONS]

Options:
  --watch [SECS]   Keep running and poll origin/main every SECS seconds (default: 15),
                   auto-pulling, rebuilding changed/stale targets, and restarting serve.py.
  --no-run         Pull and rebuild changed/stale artifacts, then exit without starting serve.py.
  --port PORT      Port for tools/serve.py (default: 8081).
  --branch NAME    Git branch to track (default: main).
  --stash          Auto-stash uncommitted changes before fast-forwarding.
  -h, --help       Show this help message.
USAGE
}

while [ $# -gt 0 ]; do
  case "$1" in
    --watch)
      WATCH=1
      if [ $# -ge 2 ] && printf '%s' "$2" | grep -Eq '^[0-9]+$'; then
        INTERVAL="$2"
        shift
      fi
      ;;
    --no-run) NO_RUN=1 ;;
    --port)
      PORT="${2:?--port requires a value}"
      shift
      ;;
    --branch)
      BRANCH="${2:?--branch requires a value}"
      shift
      ;;
    --stash) AUTO_STASH=1 ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
  shift
done

log() {
  printf '[update %s] %s\n' "$(date '+%H:%M:%S')" "$*"
}

wasm_is_stale() {
  pkg_wasm="$REPO/viewer/pkg/vectra_layer_viz_bg.wasm"
  pkg_js="$REPO/viewer/pkg/vectra_layer_viz.js"
  if [ ! -f "$pkg_wasm" ] || [ ! -f "$pkg_js" ]; then
    return 0
  fi
  # Match tools/serve.py's exact freshness probe (checks target wasm + viewer/pkg).
  if [ -f "$REPO/tools/check_fresh.py" ]; then
    if ! python3 "$REPO/tools/check_fresh.py" --web-only >/dev/null 2>&1; then
      return 0
    fi
  fi
  # Also catch .wgsl shaders or tessera-render sources newer than viewer/pkg wasm.
  if [ -n "$(find "$REPO/crates/vectra-layer-viz/src" "$REPO/crates/tessera-render/src" \
      -type f \( -name '*.rs' -o -name '*.wgsl' \) -newer "$pkg_wasm" 2>/dev/null | head -n 1)" ]; then
    return 0
  fi
  return 1
}

cli_is_stale() {
  if [ -f "$REPO/tools/check_fresh.py" ]; then
    if python3 - "$REPO" << 'PY'
import json, subprocess, sys
repo = sys.argv[1]
p = subprocess.run([sys.executable, repo + "/tools/check_fresh.py", "--json"],
                   capture_output=True, text=True)
try:
    rep = json.loads(p.stdout)
    sys.exit(0 if rep.get("cli_reasons") else 1)
except Exception:
    sys.exit(1)
PY
    then
      return 0
    fi
  fi
  return 1
}

rebuild_if_needed() {
  old_sha="$1"
  new_sha="$2"
  need_wasm=0
  need_cli=0

  if wasm_is_stale; then
    need_wasm=1
  fi
  if cli_is_stale; then
    need_cli=1
  fi

  if [ -n "$old_sha" ] && [ "$old_sha" != "$new_sha" ]; then
    changed="$(git diff --name-only "$old_sha" "$new_sha" || true)"
    if printf '%s\n' "$changed" | grep -Eq '^(crates/(tessera-render|vectra-layer-viz)/|Cargo\.(toml|lock)$)'; then
      need_wasm=1
    fi
    if printf '%s\n' "$changed" | grep -Eq '^crates/(tessera-slicer|tessera-export|vectra-cli|vectra-core|vectra-motion|vectra-safety)/'; then
      need_cli=1
    fi
  fi

  if [ "$need_wasm" -eq 1 ]; then
    log "Rebuilding WASM viewer package (scripts/build-layer-viz-wasm.sh)..."
    sh "$REPO/scripts/build-layer-viz-wasm.sh"
  else
    log "WASM viewer package up to date (skipping Rust/WASM build)."
  fi

  if [ "$need_cli" -eq 1 ]; then
    log "Rebuilding vectra-cli + benchy.vir..."
    if [ -f "$REPO/tools/watch_rebuild.py" ]; then
      python3 "$REPO/tools/watch_rebuild.py" --once
    else
      cargo build --release -p vectra-cli
    fi
  fi
}

SELF_UPDATED=0

# Fetch and fast-forward; returns 0 if updated, 10 if already up to date.
pull_update() {
  initial="$1"
  SELF_UPDATED=0
  git fetch origin "$BRANCH" --prune --quiet
  old_sha="$(git rev-parse HEAD)"
  remote_sha="$(git rev-parse "origin/$BRANCH")"

  if [ "$old_sha" = "$remote_sha" ]; then
    if [ "$initial" -eq 1 ]; then
      log "Already at origin/$BRANCH ($(git rev-parse --short HEAD))."
      rebuild_if_needed "$old_sha" "$remote_sha"
    fi
    return 10
  fi

  if ! git diff --quiet || ! git diff --cached --quiet; then
    if [ "$AUTO_STASH" -eq 1 ]; then
      log "Stashing local changes before pull..."
      git stash push -m "auto-stash by update-and-run.sh $(date '+%Y-%m-%d %H:%M:%S')"
    else
      log "WARN: working tree has uncommitted changes; skipping pull (re-run with --stash to auto-stash)."
      return 10
    fi
  fi

  cur_branch="$(git rev-parse --abbrev-ref HEAD)"
  if [ "$cur_branch" != "$BRANCH" ]; then
    git checkout "$BRANCH"
  fi

  log "Updating $BRANCH: $(git rev-parse --short "$old_sha") -> $(git rev-parse --short "$remote_sha")"
  git merge --ff-only "origin/$BRANCH"
  if git diff --name-only "$old_sha" "$remote_sha" | grep -qx 'scripts/update-and-run.sh'; then
    SELF_UPDATED=1
  fi
  rebuild_if_needed "$old_sha" "$remote_sha"
  return 0
}

SERVER_PID=""

stop_server() {
  if [ -n "$SERVER_PID" ] && kill -0 "$SERVER_PID" 2>/dev/null; then
    log "Stopping serve.py (pid $SERVER_PID)..."
    kill "$SERVER_PID" 2>/dev/null || true
    wait "$SERVER_PID" 2>/dev/null || true
  fi
  SERVER_PID=""
}

start_server_bg() {
  stop_server
  log "Starting tools/serve.py on port $PORT -> http://localhost:$PORT/viewer/"
  python3 "$REPO/tools/serve.py" --port "$PORT" &
  SERVER_PID="$!"
}

reexec_self() {
  stop_server
  log "scripts/update-and-run.sh updated; re-executing..."
  set -- --port "$PORT" --branch "$BRANCH"
  if [ "$WATCH" -eq 1 ]; then
    set -- "$@" --watch "$INTERVAL"
  fi
  if [ "$NO_RUN" -eq 1 ]; then
    set -- "$@" --no-run
  fi
  if [ "$AUTO_STASH" -eq 1 ]; then
    set -- "$@" --stash
  fi
  exec sh "$REPO/scripts/update-and-run.sh" "$@"
}

# Initial fetch + sync + rebuild
pull_update 1 || true
if [ "$SELF_UPDATED" -eq 1 ]; then
  reexec_self
fi

if [ "$NO_RUN" -eq 1 ]; then
  log "Done (--no-run)."
  exit 0
fi

if [ "$WATCH" -eq 0 ]; then
  log "Starting tools/serve.py on port $PORT -> http://localhost:$PORT/viewer/"
  exec python3 "$REPO/tools/serve.py" --port "$PORT"
fi

trap 'stop_server; exit 0' INT TERM EXIT
start_server_bg
log "Watching origin/$BRANCH every ${INTERVAL}s for updates (Ctrl-C to stop)..."

while true; do
  sleep "$INTERVAL"
  if pull_update 0; then
    if [ "$SELF_UPDATED" -eq 1 ]; then
      reexec_self
    fi
    log "Update applied; restarting serve.py..."
    start_server_bg
  elif [ -n "$SERVER_PID" ] && ! kill -0 "$SERVER_PID" 2>/dev/null; then
    log "WARN: serve.py exited unexpectedly; restarting..."
    start_server_bg
  fi
done
