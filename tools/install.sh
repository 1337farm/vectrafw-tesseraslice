#!/usr/bin/env bash
# tools/install.sh — fast, idempotent, repo-local installation of ALL external
# tooling used by this repo's dev gates:
#   1. cargo (expected at /home/dan/.cargo/bin — just PATH, nothing to install)
#   2. Playwright (pinned 1.64.1)  -> tools/playwright/   (node_modules+browsers ignored)
#   3. Chromium system libs + fonts (for headless Playwright/SwiftShader)
#   4. PrusaSlicer CLI            -> tools/prusaslicer/  (3.0.0-alpha12 via flathub-beta
#                                 flatpak, repo-local; 2.9.2 arm64 deb as fallback)
#   5. reference fixture          -> tests/fixtures/ref_cube.gcode (regenerated if missing)
#   6. wasm-bindgen CLI (0.2.130)-> tools/wasm-bindgen/ (repo-local; matches
#                                 Cargo.lock wasm-bindgen lib for vectra-layer-viz pkg)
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

# ------------------------------------------------------- 0. Node LTS
# Pinned Node 22 LTS, repo-local (git-ignored). System node on some hosts is
# ancient (v12) and cannot run the pinned playwright (engines: node >= 20)
# or npm-ci the lockfileVersion-3 lockfile. Official nodejs.org tarballs only.
NODEVER="v22.23.5"
NODEDIR="$TOOLS/node"
case "$(uname -s)-$(uname -m)" in
  Darwin-arm64)  NODETRIPLE="darwin-arm64" ;;
  Darwin-x86_64) NODETRIPLE="darwin-x64" ;;
  Linux-aarch64|Linux-arm64) NODETRIPLE="linux-arm64" ;;
  Linux-x86_64)  NODETRIPLE="linux-x64" ;;
  *) NODETRIPLE="" ;;
esac
if [ -x "$NODEDIR/bin/node" ] && "$NODEDIR/bin/node" --version 2>/dev/null | grep -q "^${NODEVER}$"; then
  log "node already installed ($("$NODEDIR/bin/node" --version))"
else
  if [ -n "$NODETRIPLE" ]; then
    log "installing node $NODEVER ($NODETRIPLE) into $NODEDIR (repo-local)"
    mkdir -p "$NODEDIR"
    TNODE="$(mktemp -d)"
    SHA_WANT="$(curl -sS -m 60 "https://nodejs.org/dist/$NODEVER/SHASUMS256.txt" | grep "node-$NODEVER-$NODETRIPLE.tar.xz" | awk '{print $1}')"
    curl -sS -m 300 -o "$TNODE/node.txz" "https://nodejs.org/dist/$NODEVER/node-$NODEVER-$NODETRIPLE.tar.xz"
    SHA_GOT="$(shasum -a 256 "$TNODE/node.txz" 2>/dev/null | awk '{print $1}')"
    [ -n "$SHA_WANT" ] && [ "$SHA_WANT" = "$SHA_GOT" ] || { echo "[install] node tarball checksum mismatch" >&2; exit 1; }
    tar -xJf "$TNODE/node.txz" -C "$TNODE"
    rm -rf "$NODEDIR"
    mv "$TNODE/node-$NODEVER-$NODETRIPLE" "$NODEDIR"
    rm -rf "$TNODE"
    log "installed: $("$NODEDIR/bin/node" --version) / npm $("$NODEDIR/bin/npm" --version)"
  else
    log "WARN: unknown platform $(uname -s)-$(uname -m) — skipping repo-local node, using PATH node"
  fi
fi
export PATH="$NODEDIR/bin:$PATH"

# ------------------------------------------------------- 2. Playwright (node)
PW="$TOOLS/playwright"
if [ -d "$PW/node_modules/playwright" ]; then
  log "playwright already installed ($(node -e "console.log(require('$PW/node_modules/playwright/package.json').version)"))"
else
  log "installing playwright (pinned, lockfile) into $PW"
  npm --prefix "$PW" ci --cache "$TOOLS/npm-cache" --no-audit --no-fund
fi
export PLAYWRIGHT_BROWSERS_PATH="$PW/browsers"
if [ ! -d "$PLAYWRIGHT_BROWSERS_PATH" ] || [ -z "$(ls -A "$PLAYWRIGHT_BROWSERS_PATH" 2>/dev/null)" ]; then
  log "downloading chromium headless shell into $PLAYWRIGHT_BROWSERS_PATH"
  npx --prefix "$PW" playwright install chromium
else
  log "chromium already present in $PLAYWRIGHT_BROWSERS_PATH"
fi

# ------------------------------------- 3. Chromium system libs + fonts (Skia)
# Headless chromium needs libatk/fontconfig/etc., and WITHOUT a font it dies
# with FATAL SkFontMgr_FontConfigInterface when a page draws canvas text.
# Proven on Debian trixie aarch64 (rootless, no sudo): ldd on the bundled
# headless shell reports zero "not found" with LD_LIBRARY_PATH below, and the
# legacy WebGL viewer smoke (tools/smoke_viewer.cjs, three.js) passes headless
# via SwiftShader GLES. The NATIVE heat viewer (vectra-layer-viz WASM via wgpu)
# needs the WebGPU navigator.gpu API instead -- absent in headless chromium on
# adapter-less hosts (requestAdapter unreachable) -- so tools/smoke_heat_modes.py
# records HOST-BLOCKED there. Different GPU paths; see tools/README.md.
CHROMIUM_APT_PKGS="libatk1.0-0t64 libatk-bridge2.0-0t64 libatspi2.0-0t64 libcups2t64 libdrm2 libxkbcommon0 libxcomposite1 libxdamage1 libxfixes3 libxrandr2 libgbm1 libpango-1.0-0 libcairo2 libnss3 libnspr4 fontconfig fonts-dejavu-core libavahi-client3 libavahi-common3"
LIBDIR="$TOOLS/chromium-libs"
case "$(uname -m)" in
  aarch64|arm64) _CHROM_LIBDIR="$LIBDIR/root/usr/lib/aarch64-linux-gnu" ;;
  x86_64)        _CHROM_LIBDIR="$LIBDIR/root/usr/lib/x86_64-linux-gnu" ;;
  *)             _CHROM_LIBDIR="$LIBDIR/root/usr/lib/$(uname -m)-linux-gnu" ;;
esac
# Verify the extracted libs actually satisfy the bundled headless shell.
# Prints MISSING count; exit 0 only when ldd reports zero "not found".
verify_chromium_libs() {
  [ -f "$_CHROM_LIBDIR/libatk-1.0.so.0" ] || return 1
  _shell="$(ls -d "$TOOLS/playwright/browsers"/chromium_headless_shell-*/chrome-headless-shell-*/chrome-headless-shell \
    "$HOME/.cache/ms-playwright"/chromium_headless_shell-*/chrome-headless-shell-*/chrome-headless-shell 2>/dev/null | head -1)"
  [ -n "${_shell:-}" ] && [ -f "$_shell" ] || return 1
  command -v ldd >/dev/null 2>&1 || return 0
  _missing="$(LD_LIBRARY_PATH="$_CHROM_LIBDIR${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" ldd "$_shell" 2>/dev/null | grep -c "not found" || true)"
  [ "${_missing:-1}" = "0" ]
}
if ldconfig -p 2>/dev/null | grep -q "libatk-1.0.so.0" && fc-list 2>/dev/null | grep -qi dejavu; then
  log "chromium system libs + fonts already present system-wide"
else
  mkdir -p "$LIBDIR/debs"
  if verify_chromium_libs; then
    log "chromium libs already extracted in $LIBDIR (ldd clean) — skipping download"
  else
  log "chromium libs/fonts missing -> installing into $LIBDIR (repo-local)"
  if command -v apt-get >/dev/null 2>&1 && [ "$(id -u)" = "0" ]; then
    apt-get install -y $CHROMIUM_APT_PKGS
  else
    # unprivileged: download .debs and extract locally
    cd "$LIBDIR/debs"
    apt-get install --print-uris -y $CHROMIUM_APT_PKGS 2>/dev/null \
      | grep -oE "'https?://[^']+'" | tr -d "'" > uris.txt || true
    while read -r u; do
      f="$(basename "$u")"; [ -f "$f" ] || curl -fsS -m 180 -O "$u" || echo "[install] WARN download failed: $u"
    done < uris.txt
    for d in *.deb; do [ -f "$d" ] && dpkg -x "$d" "$LIBDIR/root"; done
    cd "$REPO"
    # fontconfig config pointing at the extracted fonts
    mkdir -p "$LIBDIR/root/etc/fonts" "$LIBDIR/fontcache"
    if [ ! -f "$LIBDIR/root/etc/fonts/fonts.conf" ]; then
      cat > "$LIBDIR/fonts.conf" <<EOF
<?xml version="1.0"?>
<!DOCTYPE fontconfig SYSTEM "fonts.dtd">
<fontconfig>
  <dir>$LIBDIR/root/usr/share/fonts</dir>
  <cachedir>$LIBDIR/fontcache</cachedir>
</fontconfig>
EOF
    fi
    log "extracted $(ls "$LIBDIR/debs" | wc -l) debs into $LIBDIR/root"
    if verify_chromium_libs; then
      log "chromium libs VERIFIED (ldd: zero missing on bundled headless shell)"
      log "use via: LD_LIBRARY_PATH=$_CHROM_LIBDIR / FONTCONFIG_FILE=$LIBDIR/fonts.conf"
      log "  (tools/smoke_viewer.cjs sets both itself; see tools/README.md)"
    else
      echo "[install] WARN: chromium libs extracted but ldd still reports missing entries —" >&2
      echo "[install] WARN: browser smoke may fail; re-run sh tools/install.sh after network recovers" >&2
    fi
  fi
  fi
fi

# --------------------------------- 3b. Heat-smoke python deps + WebGPU probe
# tools/smoke_heat_modes.py needs python playwright + pillow; the browsers it
# drives come from the playwright step above. The probe below launches the
# same browser the same way and reports whether navigator.gpu exists here:
# READY (real pixel proof possible) vs HOST-BLOCKED (WebGPU absent; the heat
# script records that and exits 0 -- legacy WebGL smoke is unaffected).
if ! python3 -c "import PIL, playwright" 2>/dev/null; then
  log "installing python deps for heat smoke (pillow, playwright)"
  pip install --quiet pillow playwright 2>&1 | tail -1 || \
    log "WARN: pip install pillow/playwright failed -- heat smoke will report its own hint"
else
  log "python heat-smoke deps present (pillow + playwright)"
fi
verify_webgpu() {
  VK_FULL="$(ls -d "$TOOLS/playwright/browsers"/chromium-*/chrome-linux-*/chrome 2>/dev/null | head -1)"
  [ -f "$VK_FULL" ] || VK_FULL="$(ls -d "$TOOLS/playwright/browsers"/chromium_headless_shell-*/chrome-headless-shell-*/chrome-headless-shell 2>/dev/null | head -1)"
  [ -n "${VK_FULL:-}" ] && [ -f "$VK_FULL" ] || { echo "HOST-BLOCKED (no browser yet)"; return 1; }
  # Ask Chrome itself (SystemInfo.getInfo, browser target): featureStatus.webgpu
  # is "enabled" only when a usable adapter exists. about:blank probing does
  # NOT work (opaque origin is not a secure context, so navigator.gpu is always
  # hidden there); this needs no page at all.
  VK_ICD_FILENAMES="$(dirname -- "$VK_FULL")/vk_swiftshader_icd.json" \
    LD_LIBRARY_PATH="$_CHROM_LIBDIR${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" \
    FONTCONFIG_FILE="$LIBDIR/fonts.conf" PLAYWRIGHT_BROWSERS_PATH="$TOOLS/playwright/browsers" \
    python3 - "$VK_FULL" <<'PYEOF' 2>/dev/null
import sys
from playwright.sync_api import sync_playwright
exe = sys.argv[1]
with sync_playwright() as p:
    b = p.chromium.launch(executable_path=exe, args=["--no-sandbox", "--enable-unsafe-swiftshader",
        "--use-angle=swiftshader", "--enable-features=AllowSwiftShaderFallback"],
        ignore_default_args=["--disable-gpu", "--disable-software-rasterizer"])
    s = b.new_browser_cdp_session()
    print(s.send("SystemInfo.getInfo")["gpu"]["featureStatus"].get("webgpu", "?"))
    b.close()
PYEOF
}
_webgpu="$(verify_webgpu 2>/dev/null || true)"
case "$_webgpu" in
  *enabled*) log "webgpu probe: READY (SystemInfo webgpu=$_webgpu -- heat pixel-proof can run)" ;;
  *)         log "webgpu probe: HOST-BLOCKED (SystemInfo webgpu=${_webgpu:-unknown} -- browser heat smoke records HOST-BLOCKED; use tools/smoke_heat_native.py for real pixel proof, WebGL smoke unaffected)" ;;
esac

# ------------------------------------------------------- 4. PrusaSlicer CLI
PSDIR="$TOOLS/prusaslicer"
mkdir -p "$PSDIR"
PSVER=""
if [ -x "$PSDIR/prusa-slicer-3x" ]; then
  PSVER="$("$PSDIR/prusa-slicer-3x" --version 2>/dev/null | head -1 || true)"
fi
if [ -z "$PSVER" ] && [ -x "$PSDIR/prusa-slicer" ]; then
  PSVER="$("$PSDIR/prusa-slicer" --version 2>/dev/null | head -1 || true)"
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
       while read -r u; do f="$(basename "$u")"; [ -f "$f" ] || curl -fsSL -m 300 -O "$u" || rm -f "$f"; done < uris.txt
       for d in *.deb; do [ -f "$d" ] && dpkg -x "$d" "$FPRT/root" 2>/dev/null || true; done)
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
    # SECURITY (WEB-11): always https — a plain-http .deb can be MITM-swapped.
    [ -f prusa-slicer_2.9.2+dfsg-1_arm64.deb ] || curl -sS -m 300 -O "https://ftp.debian.org/debian/pool/main/p/prusa-slicer/prusa-slicer_2.9.2+dfsg-1_arm64.deb" || true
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

# ------------------------------------------------------- 6. wasm-bindgen CLI
# Pinned to the Cargo.lock wasm-bindgen lib (0.2.130) — the CLI minor must
# match the lib minor or the generated JS glue mismatches at runtime.
# Used by: cargo build -p vectra-layer-viz --target wasm32-unknown-unknown, then
#   tools/wasm-bindgen/bin/wasm-bindgen --target web --out-dir crates/vectra-layer-viz/pkg \
#     target/wasm32-unknown-unknown/debug/vectra_layer_viz.wasm
WBGVER="0.2.130"
WBGDIR="$TOOLS/wasm-bindgen"
if [ -x "$WBGDIR/bin/wasm-bindgen" ] && "$WBGDIR/bin/wasm-bindgen" --version 2>/dev/null | grep -q "$WBGVER"; then
  log "wasm-bindgen already installed ($("$WBGDIR/bin/wasm-bindgen" --version))"
else
  log "installing wasm-bindgen-cli $WBGVER into $WBGDIR (repo-local)"
  # Fast path: pinned upstream tarball (source build via cargo install takes
  # >10 min and trips sandboxed shells; same version either way).
  case "$(uname -m)" in
    aarch64|arm64) WBGTRIPLE="aarch64-unknown-linux-gnu" ;;
    x86_64)        WBGTRIPLE="x86_64-unknown-linux-gnu" ;;
    *)             WBGTRIPLE="" ;;
  esac
  mkdir -p "$WBGDIR"
  if [ -n "${WBGTRIPLE:-}" ] && curl -fsSL -m 180 \
      -o "$WBGDIR/wbg.tgz" "https://github.com/wasm-bindgen/wasm-bindgen/releases/download/$WBGVER/wasm-bindgen-$WBGVER-$WBGTRIPLE.tar.gz"; then
    mkdir -p "$WBGDIR/bin"
    tar xzf "$WBGDIR/wbg.tgz" -C "$WBGDIR" --strip-components=1 \
      "wasm-bindgen-$WBGVER-$WBGTRIPLE/wasm-bindgen" \
      "wasm-bindgen-$WBGVER-$WBGTRIPLE/wasm-bindgen-test-runner"
    mv "$WBGDIR/wasm-bindgen" "$WBGDIR/wasm-bindgen-test-runner" "$WBGDIR/bin/"
    rm "$WBGDIR/wbg.tgz"
  else
    # Fallback: build from source (slow).
    cargo install wasm-bindgen-cli --version "$WBGVER" --root "$WBGDIR"
  fi
  log "installed: $("$WBGDIR/bin/wasm-bindgen" --version)"
fi

# ------------------------------------------------------- 5. reference fixture
FIX="$REPO/tests/fixtures/ref_cube.gcode"
if [ -f "$FIX" ]; then
  log "fixture exists: $FIX ($(wc -l < "$FIX") lines)"
else
  log "regenerating $FIX with the installed CLI (matched profile: 0.228mm, 4 perimeters, 20% gyroid, 4 top/3 bottom)"
  "$REPO/tools/regen_ref_cube.sh"
fi

# ------------------------------------------------------- 7. push validation hook
# Mandatory automated validation on every push: .git/hooks/pre-push runs
# tools/validate.sh (full gate), or validate.sh --ledger-only when the push
# touches nothing but the claim ledger mirrors (fail-closed classification
# in the hook itself; pass/fail from runtime error logs only for the smoke
# leg). Local hooks are not cloned — install.sh is the way.
HOOK="$REPO/.git/hooks/pre-push"
if [ ! -f "$HOOK" ]; then
  mkdir -p "$REPO/.git/hooks"
  cat > "$HOOK" <<'HOOK_EOF'
#!/bin/sh
# Mandatory automated validation before any push (2026-11-05 directive).
# Ledger-only pushes (claim stake/record bookkeeping: the four ledger mirrors
# below, nothing else) run validate.sh --ledger-only; any other path, a new
# or deleted ref, or a classification failure runs the full gate (fail-closed).
ledger_only=1 seen=0
ZERO=0000000000000000000000000000000000000000
while read -r _local_ref local_sha _remote_ref remote_sha; do
  seen=1
  case "$local_sha" in "$ZERO") continue ;; esac
  case "$remote_sha" in "$ZERO") ledger_only=0; continue ;; esac
  pushed=$(git diff --name-only "$remote_sha" "$local_sha" -- 2>/dev/null) || { ledger_only=0; continue; }
  [ -z "$pushed" ] && continue
  while IFS= read -r f; do
    case "$f" in
      docs/development/CLAIMS_LEDGER.md|claims/claims.jsonl|docs/development/FEATURE_WORK_LEDGER.md|docs/development/LEDGER_CLEANUP_PLAN.md) ;;
      *) ledger_only=0; break ;;
    esac
  done <<EOF
$pushed
EOF
done
# CLAIM-1000: snapshot the gate script set before exec so concurrent
# working-tree edits cannot shift bytes under a running gate. The snapshot
# lives under .git/ (never pushed, keeps git context): frozen copies of the
# gate scripts at their repo-relative paths plus symlinks for everything else,
# so the $0-derived repo roots in validate.sh / check_*.sh / smoke_viewer.cjs
# keep working with zero gate changes. Served data (docs, fixtures, target/,
# viewer/) stays live by symlink; only gate logic is frozen. Any snapshot
# failure falls back to the live full gate (fail-closed: never ledger-only).
MODE=full
if [ "$seen" = 1 ] && [ "$ledger_only" = 1 ]; then
  MODE=ledger
fi
REPO_TOP="$(git rev-parse --show-toplevel 2>/dev/null)" || REPO_TOP=""
if [ -z "$REPO_TOP" ]; then
  exec sh tools/validate.sh
fi
SNAP="$(mktemp -d "$REPO_TOP/.git/pre-push-snap.XXXXXX" 2>/dev/null)" || exec sh "$REPO_TOP/tools/validate.sh"
trap 'rm -rf "$SNAP"' EXIT INT TERM HUP
snap_fail=0
mkdir -p "$SNAP/tools/hil" "$SNAP/viewer/tests" || snap_fail=1
if [ "$snap_fail" = 0 ]; then
  for f in \
    tools/validate.sh \
    tools/slice_benchy.sh tools/slice_fixture.sh \
    tools/test_claim_sh.sh \
    tools/check_fixture_md5.sh tools/check_catalog_pins.sh tools/verify_fixture_pins.sh \
    tools/fixtures.sh tools/fixtures_lib.sh \
    tools/smoke_viewer.cjs tools/serve.py tools/test_serve_slice.py tools/clean_artifacts.py \
    tools/hil/hil_refs_test.js \
  ; do
    if ! cp -p "$REPO_TOP/$f" "$SNAP/$f" 2>/dev/null; then snap_fail=1; break; fi
  done
fi
if [ "$snap_fail" = 0 ]; then
  for e in "$REPO_TOP"/*; do
    b="${e##*/}"
    case "$b" in tools|viewer) continue ;; esac
    if ! ln -s "$e" "$SNAP/$b" 2>/dev/null; then snap_fail=1; break; fi
  done
fi
if [ "$snap_fail" = 0 ]; then
  for e in "$REPO_TOP"/.[!.]* "$REPO_TOP"/..?*; do
    if [ ! -e "$e" ] && [ ! -L "$e" ]; then continue; fi
    b="${e##*/}"
    case "$b" in .git) continue ;; esac
    if [ -e "$SNAP/$b" ] || [ -L "$SNAP/$b" ]; then continue; fi
    if ! ln -s "$e" "$SNAP/$b" 2>/dev/null; then snap_fail=1; break; fi
  done
fi
if [ "$snap_fail" = 0 ]; then
  for e in "$REPO_TOP/tools"/*; do
    if [ ! -e "$e" ] && [ ! -L "$e" ]; then continue; fi
    b="${e##*/}"
    case "$b" in
      validate.sh|slice_benchy.sh|slice_fixture.sh|test_claim_sh.sh|check_fixture_md5.sh|check_catalog_pins.sh|verify_fixture_pins.sh|fixtures.sh|fixtures_lib.sh|smoke_viewer.cjs|serve.py|test_serve_slice.py|clean_artifacts.py|hil) continue ;;
    esac
    if ! ln -s "$e" "$SNAP/tools/$b" 2>/dev/null; then snap_fail=1; break; fi
  done
fi
if [ "$snap_fail" = 0 ] && [ -d "$REPO_TOP/tools/hil" ]; then
  for e in "$REPO_TOP/tools/hil"/*; do
    if [ ! -e "$e" ] && [ ! -L "$e" ]; then continue; fi
    b="${e##*/}"
    case "$b" in hil_refs_test.js) continue ;; esac
    if ! ln -s "$e" "$SNAP/tools/hil/$b" 2>/dev/null; then snap_fail=1; break; fi
  done
fi
if [ "$snap_fail" = 0 ] && [ -d "$REPO_TOP/viewer" ]; then
  for e in "$REPO_TOP/viewer"/*; do
    if [ ! -e "$e" ] && [ ! -L "$e" ]; then continue; fi
    b="${e##*/}"
    case "$b" in tests) continue ;; esac
    if ! ln -s "$e" "$SNAP/viewer/$b" 2>/dev/null; then snap_fail=1; break; fi
  done
fi
if [ "$snap_fail" = 0 ] && [ -d "$REPO_TOP/viewer/tests" ]; then
  for t in "$REPO_TOP"/viewer/tests/*.js; do
    if [ ! -e "$t" ]; then continue; fi
    if ! cp -p "$t" "$SNAP/viewer/tests/${t##*/}" 2>/dev/null; then snap_fail=1; break; fi
  done
fi
if [ "$snap_fail" = 1 ]; then
  rm -rf "$SNAP"
  trap - EXIT INT TERM HUP
  exec sh "$REPO_TOP/tools/validate.sh"
fi
echo "pre-push: gate snapshot $SNAP (mode: $MODE)" >&2
if [ "$MODE" = ledger ]; then
  sh "$SNAP/tools/validate.sh" --ledger-only; rc=$?
else
  sh "$SNAP/tools/validate.sh"; rc=$?
fi
rm -rf "$SNAP"
trap - EXIT INT TERM HUP
exit $rc
HOOK_EOF
  chmod +x "$HOOK"
  log "installed pre-push hook -> tools/validate.sh"
fi

# ------------------------------------------------------- 8. app-local binaryen (wasm-opt)
# wasm-opt shrinks the layer-viz wasm ~47% (597 KB -> 314 KB, measured 2026-11-12,
# binaryen 120, -Oz). The npm wasm-opt wrapper ships no aarch64 binary, so fetch
# Debian's binaryen arm64 debs and unpack them repo-locally under tools/binaryen/.
BINDIR="$TOOLS/binaryen"
if [ -x "$BINDIR/usr/bin/wasm-opt" ]; then
  log "binaryen already installed at $BINDIR"
else
  log "installing app-local binaryen into $BINDIR (apt download, arm64 debs)"
  TMPD="$(mktemp -d)"
  (cd "$TMPD" && apt-get download binaryen libbinaryen 2>/dev/null || apt-get download binaryen)
  mkdir -p "$BINDIR"
  for d in "$TMPD"/*.deb; do dpkg -x "$d" "$BINDIR" 2>/dev/null || true; done
  rm -rf "$TMPD"
  if [ -x "$BINDIR/usr/bin/wasm-opt" ]; then
    log "binaryen installed: $BINDIR/usr/bin/wasm-opt"
  else
    log "WARN: binaryen download failed — layer-viz wasm will build unoptimized"
  fi
fi

# app-local esbuild for the tree-shaken viewer bundle (scripts/build-viewer-bundle.sh)
ESB="$TOOLS/esbuild"
if [ -x "$ESB/node_modules/esbuild/bin/esbuild" ]; then
  log "esbuild already installed at $ESB"
else
  log "installing app-local esbuild into $ESB"
  mkdir -p "$ESB"
  (cd "$ESB" && npm install esbuild --no-audit --no-fund --loglevel=error 2>/dev/null) || log "WARN: esbuild install failed — viewer bundle will not build"
fi

# ------------------------------------------------------- 9. repo-local Vulkan ICDs
# Needed by layer-viz-headless (native Rust wgpu offscreen renderer) on hosts
# without system mesa-vulkan-drivers / libvulkan1 (e.g. headless Raspberry Pi).
VKDIR="$TOOLS/vulkan"
if ls /usr/share/vulkan/icd.d/*.json >/dev/null 2>&1 && ( /usr/sbin/ldconfig -p 2>/dev/null || ldconfig -p 2>/dev/null || true ) | grep -q "libvulkan.so.1"; then
  log "vulkan ICDs + libvulkan1 already present system-wide"
elif [ -d "$VKDIR/icd" ] && ls "$VKDIR/icd"/*.json >/dev/null 2>&1; then
  log "vulkan ICDs already installed at $VKDIR"
else
  log "installing repo-local Vulkan ICDs (libvulkan1 + mesa-vulkan-drivers) into $VKDIR"
  mkdir -p "$VKDIR/debs" "$VKDIR/root" "$VKDIR/icd"
  if command -v apt-get >/dev/null 2>&1; then
    (
      cd "$VKDIR/debs"
      apt-get install --print-uris -y libvulkan1 mesa-vulkan-drivers 2>/dev/null \
        | grep -oE "'https?://[^']+'" | tr -d "'" > uris.txt || true
      while read -r u; do
        f="$(basename "$u")"
        [ -f "$f" ] || curl -fsSL -m 180 -O "$u" || echo "[install] WARN vulkan deb download failed: $u"
      done < uris.txt
      for d in *.deb; do [ -f "$d" ] && dpkg -x "$d" "$VKDIR/root"; done
    )
    if [ -d "$VKDIR/root/usr/share/vulkan/icd.d" ]; then
      for j in "$VKDIR/root/usr/share/vulkan/icd.d"/*.json; do
        [ -f "$j" ] || continue
        sed "s|\"/usr/|\"$VKDIR/root/usr/|g" "$j" > "$VKDIR/icd/$(basename "$j")"
      done
      log "vulkan ICDs installed in $VKDIR/icd ($(ls "$VKDIR/icd"/*.json | wc -l) manifests)"
    else
      log "WARN: vulkan ICD extraction produced no manifests"
    fi
  else
    log "WARN: apt-get not available — skipping repo-local Vulkan ICD install"
  fi
fi

log "DONE. Validate any time with: sh tools/validate.sh (native headless: layer-viz-headless)
Layer-viz wasm build (optimized): sh scripts/build-layer-viz-wasm.sh  # wasm-bindgen + wasm-opt -Oz"
