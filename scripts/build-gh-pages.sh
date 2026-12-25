#!/usr/bin/env bash
# Builds a self-contained static web bundle for GitHub Pages / self-hosted static
# servers with zero backend server required (WASM WebGPU viewer + WASM STL slicer
# worker + Service Worker + cached sample STLs).
#
# Uses atomic staging (`<out>.staging.<pid>` -> `<out>`) and stamps the commit
# hash into `sw.js`'s cache key so live browsers never experience JS/WASM
# version skew or half-written files during rebuilds.
#
# Usage:
#   bash scripts/build-gh-pages.sh [out_dir] [--dev|--release]
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT_DIR="$REPO_ROOT/dist"
PROFILE="release"

for arg in "$@"; do
  case "$arg" in
    --dev) PROFILE="dev" ;;
    --release) PROFILE="release" ;;
    *) OUT_DIR="$arg" ;;
  esac
done

WBG_BIN="${WASM_BINDGEN:-$REPO_ROOT/tools/wasm-bindgen/bin/wasm-bindgen}"
if ! command -v "$WBG_BIN" >/dev/null 2>&1; then
  WBG_BIN="$(command -v wasm-bindgen || true)"
fi
if [ -z "$WBG_BIN" ]; then
  echo "error: wasm-bindgen CLI not found (set WASM_BINDGEN or run tools/install.sh)" >&2
  exit 1
fi

CARGO_FLAGS=(-p vectra-layer-viz --lib --target wasm32-unknown-unknown)
TARGET_SUBDIR="debug"
if [ "$PROFILE" = "release" ]; then
  CARGO_FLAGS+=(--release)
  TARGET_SUBDIR="release"
fi

echo "==> Building vectra-layer-viz (wasm32-unknown-unknown, profile=$PROFILE)..."
cargo build --manifest-path "$REPO_ROOT/Cargo.toml" "${CARGO_FLAGS[@]}"

WASM_PATH="${CARGO_TARGET_DIR:-$REPO_ROOT/target}/wasm32-unknown-unknown/${TARGET_SUBDIR}/vectra_layer_viz.wasm"
STAGE_DIR="${OUT_DIR}.staging.$$"
PREV_DIR="${OUT_DIR}.prev.$$"
cleanup() {
  rm -rf "$STAGE_DIR" "$PREV_DIR"
}
trap cleanup EXIT

# Clean any orphaned staging dirs left behind by a prior SIGKILL.
rm -rf "${OUT_DIR}.staging."* "${OUT_DIR}.prev."* 2>/dev/null || true
mkdir -p "$STAGE_DIR/pkg" "$STAGE_DIR/models"

echo "==> Running wasm-bindgen --target web..."
"$WBG_BIN" --target web --no-typescript --out-dir "$STAGE_DIR/pkg" "$WASM_PATH"

if [ "$PROFILE" = "release" ] && command -v wasm-opt >/dev/null 2>&1; then
  echo "==> Optimizing WASM with wasm-opt -Oz..."
  wasm-opt -Oz --enable-bulk-memory --enable-sign-ext --enable-mutable-globals \
    "$STAGE_DIR/pkg/vectra_layer_viz_bg.wasm" -o "$STAGE_DIR/pkg/vectra_layer_viz_bg.wasm" || true
fi

echo "==> Copying static viewer assets..."
for f in \
  index.html viewer_native.js compare_lab.js vir_worker.js slicer_worker.js \
  sw.js shots_copy.js shots_local.js manifest.json browserconfig.xml \
  favicon.ico favicon.svg favicon_16x16.ico favicon_16x16.png \
  favicon_32x32.ico favicon_32x32.png favicon_48x48.ico favicon_48x48.png \
  favicon_64x64.ico favicon_128x128.ico favicon_180x180.png favicon_192x192.png \
  favicon_256x256.ico favicon_512x512.png \
  apple-touch-icon-180x180.png apple-touch-icon-192x192.png apple-touch-icon-512x512.png; do
  if [ -f "$REPO_ROOT/viewer/$f" ]; then
    cp "$REPO_ROOT/viewer/$f" "$STAGE_DIR/$f"
  fi
done

echo "==> Bundling sample & benchmark STLs for instant client-side caching..."
for stl in 3d_benchy.stl calibration_cube.stl; do
  if [ -f "$REPO_ROOT/tests/fixtures/$stl" ]; then
    cp "$REPO_ROOT/tests/fixtures/$stl" "$STAGE_DIR/models/$stl"
  fi
done
if [ -d "$REPO_ROOT/tests/fixtures/benchmark_models" ]; then
  for stl_path in "$REPO_ROOT/tests/fixtures/benchmark_models"/*.stl; do
    [ -f "$stl_path" ] && cp "$stl_path" "$STAGE_DIR/models/$(basename "$stl_path")"
  done
fi

# Optional pre-baked default benchy.vir for instant first-load paint (if present locally).
if [ -f "${CARGO_TARGET_DIR:-$REPO_ROOT/target}/benchy.vir" ]; then
  cp "${CARGO_TARGET_DIR:-$REPO_ROOT/target}/benchy.vir" "$STAGE_DIR/benchy.vir"
fi

COMMIT_SHA="$(git -C "$REPO_ROOT" rev-parse --short HEAD 2>/dev/null || echo 'static')"
COMMIT_UTC="$(git -C "$REPO_ROOT" show -s --format=%cI HEAD 2>/dev/null || date -u +%Y-%m-%dT%H:%M:%SZ)"
BUILT_UTC="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
BUILD_TAG="${COMMIT_SHA}-${PROFILE}"

# Stamp versioned Service Worker cache key so JS + WASM update atomically with zero skew.
if [ -f "$STAGE_DIR/sw.js" ]; then
  sed "s/__BUILD_TAG__/${BUILD_TAG}/g" "$STAGE_DIR/sw.js" > "$STAGE_DIR/sw.js.tmp"
  mv "$STAGE_DIR/sw.js.tmp" "$STAGE_DIR/sw.js"
fi

cat > "$STAGE_DIR/version.json" <<EOF
{"commit":"$COMMIT_SHA","commit_utc":"$COMMIT_UTC","built_utc":"$BUILT_UTC","build_tag":"$BUILD_TAG","mode":"static-wasm","profile":"$PROFILE"}
EOF

touch "$STAGE_DIR/.nojekyll"

# Atomic directory swap: live readers never see a missing or half-written dist/.
mkdir -p "$(dirname "$OUT_DIR")"
if [ -e "$OUT_DIR" ]; then
  mv "$OUT_DIR" "$PREV_DIR"
fi
mv "$STAGE_DIR" "$OUT_DIR"
rm -rf "$PREV_DIR"

echo "==> Static bundle ready in $OUT_DIR ($BUILD_TAG)"
ls -lh "$OUT_DIR/pkg/vectra_layer_viz_bg.wasm" "$OUT_DIR/models/"
