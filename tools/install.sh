#!/usr/bin/env bash
# tools/install.sh — fast, idempotent, repo-local installation of ALL external
# tooling used by this repo's dev gates:
#   1. cargo (expected at /home/dan/.cargo/bin — just PATH, nothing to install)
#   2. PrusaSlicer CLI            -> tools/prusaslicer/  (3.0.0-alpha12 via flathub-beta
#                                 flatpak, repo-local; 2.9.2 arm64 deb as fallback)
#   3. reference fixture          -> tests/fixtures/ref_cube.gcode (regenerated if missing)
#
# Everything lands under tools/ (git-ignored except manifests/scripts/README/fixture).
# Re-running is cheap: each step skips when its artifact already exists.
# See tools/README.md for details, versions, and gotchas.
set -euo pipefail
REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO"
TOOLS="$REPO/tools"
mkdir -p "$TOOLS"

log() { echo "[install] $*"; }

# ---------------------------------------------------------------- cargo PATH
if ! command -v cargo >/dev/null 2>&1; then
  export PATH="/home/dan/.cargo/bin:$PATH"
fi
command -v cargo >/dev/null 2>&1 || { echo "[install] cargo not found even at /home/dan/.cargo/bin" >&2; exit 1; }
log "cargo $(cargo --version | awk '{print $2}')"

# ------------------------------------------------------- 2. PrusaSlicer CLI
PSDIR="$TOOLS/prusaslicer"
mkdir -p "$PSDIR"
PSVER=""
if [ -x "$PSDIR/prusa-slicer-3x" ]; then
  PSVER="$("$PSDIR/prusa-slicer-3x" --version 2>/dev/null | head -1)"
fi
if [ -z "$PSVER" ] && [ -x "$PSDIR/prusa-slicer" ]; then
  PSVER="$("$PSDIR/prusa-slicer" --version 2>/dev/null | head -1)"
fi
if [ -n "$PSVER" ]; then
  log "prusaslicer already installed: $PSVER"
else
  log "installing PrusaSlicer CLI into $PSDIR"
  # Preferred: 3.0.0-beta via flathub-beta flatpak, repo-local (git-ignored).
  # GitHub releases have NO linux aarch64 asset for 3.0; flathub-beta does.
  # Requires a flatpak runtime; if none on PATH, extract one repo-locally.
  if ! command -v flatpak >/dev/null 2>&1; then
    FPRT="$PSDIR/flatpak-runtime"
    if [ ! -x "$FPRT/usr/bin/flatpak" ]; then
      log "no system flatpak -> extracting local runtime into $FPRT"
      mkdir -p "$FPRT/debs"
      (cd "$FPRT/debs" && apt-get install --print-uris -y flatpak ostree bubblewrap xdg-dbus-proxy 2>/dev/null \
        | grep -oE "'https?://[^']+'" | tr -d "'" > uris.txt || true
       while read -r u; do f="$(basename "$u")"; [ -f "$f" ] || curl -sS -m 300 -O "$u"; done < uris.txt
       for d in *.deb; do [ -f "$d" ] && dpkg -x "$d" "$FPRT/root"; done)
    fi
    ARCH="$(uname -m)-linux-gnu"
    export LD_LIBRARY_PATH="$FPRT/root/usr/lib/$ARCH${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
    export PATH="$FPRT/root/usr/bin:$PATH"
  fi
  export XDG_DATA_HOME="$PSDIR/flatpak-data" XDG_CACHE_HOME="$PSDIR/flatpak-cache"
  if command -v dbus-run-session >/dev/null 2>&1; then
    dbus-run-session -- bash -c '
      flatpak --user remote-add --if-not-exists flathub-beta https://flathub.org/beta-repo/flathub-beta.flatpakrepo
      flatpak --user install -y flathub-beta com.prusa3d.PrusaSlicer//beta
    ' || log "flatpak beta install failed — falling back to 2.9.2 deb"
  else
    log "no dbus-run-session — skipping flatpak, using 2.9.2 deb fallback"
  fi
  if flatpak --user info com.prusa3d.PrusaSlicer//beta >/dev/null 2>&1; then
    # wrapper that runs the 3.0-beta via the repo-local flatpak data.
    # --filesystem=host: the sandbox otherwise hides /tmp and the repo from the app.
    cat > "$PSDIR/prusa-slicer-3x" <<EOF
#!/bin/sh
export XDG_DATA_HOME="$PSDIR/flatpak-data" XDG_CACHE_HOME="$PSDIR/flatpak-cache"
exec flatpak --user run --filesystem=host com.prusa3d.PrusaSlicer//beta "\$@"
EOF
    chmod +x "$PSDIR/prusa-slicer-3x"
    PSVER="$("$PSDIR/prusa-slicer-3x" --version 2>/dev/null | head -1)"
    log "installed 3.0-beta via flatpak: $PSVER"
  else
    # Fallback: PrusaSlicer 2.9.2 arm64 deb (latest with a linux aarch64 asset on GitHub;
    # PrusaSlicer >= 2.8 ships no linux assets at all, 3.0 only via flathub-beta)
    log "fallback: prusa-slicer 2.9.2 arm64 deb"
    mkdir -p "$PSDIR/cache"
    cd "$PSDIR/cache"
    [ -f prusa-slicer_2.9.2+dfsg-1_arm64.deb ] || curl -sS -m 300 -O "http://ftp.debian.org/debian/pool/main/p/prusa-slicer/prusa-slicer_2.9.2+dfsg-1_arm64.deb" || true
    cd "$REPO"
    if [ -f "$PSDIR/cache/prusa-slicer_2.9.2+dfsg-1_arm64.deb" ]; then
      dpkg -x "$PSDIR/cache/prusa-slicer_2.9.2+dfsg-1_arm64.deb" "$PSDIR/root-2x"
      cat > "$PSDIR/prusa-slicer" <<EOF
#!/bin/sh
DIR="\$(CDPATH= cd -- "\$(dirname -- "$0")" && pwd)"
export LD_LIBRARY_PATH="\$DIR/root-2x/usr/lib/aarch64-linux-gnu\${LD_LIBRARY_PATH:+:\$LD_LIBRARY_PATH}"
export HOME="\$DIR/home"; mkdir -p "\$HOME"
exec "\$DIR/root-2x/usr/bin/prusa-slicer" "\$@"
EOF
      chmod +x "$PSDIR/prusa-slicer"
      PSVER="$("$PSDIR/prusa-slicer" --version 2>/dev/null | head -1)"
      log "installed fallback: $PSVER"
    else
      log "WARN: could not obtain any PrusaSlicer build (network?) — reference fixture not regenerated"
    fi
  fi
fi

# ------------------------------------------------------- 3. reference fixture
FIX="$REPO/tests/fixtures/ref_cube.gcode"
if [ -f "$FIX" ]; then
  log "fixture exists: $FIX ($(wc -l < "$FIX") lines)"
else
  log "regenerating $FIX with the installed CLI (matched profile: 0.228mm, 4 perimeters, 20% gyroid, 4 top/3 bottom)"
  "$REPO/tools/regen_ref_cube.sh"
fi

log "DONE. Verify with: cargo test -p tessera-render"
