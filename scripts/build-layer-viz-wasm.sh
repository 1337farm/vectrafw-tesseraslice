#!/bin/sh
# Build the vectra-layer-viz wasm pkg and shrink it with wasm-opt -Oz.
# Produces crates/vectra-layer-viz/pkg/ and syncs to viewer/pkg/ (both gitignored).
# Measured 2026-11-12: 597 031 B -> 313 956 B (-47%) with binaryen 120 -Oz;
# ship set 3.79 MB -> 3.51 MB. wasm-opt parses the output (load-time validation).
set -e
REPO="$(cd "$(dirname "$0")/.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
cd "$REPO"

# Resolve Cargo's actual target directory (honors CARGO_TARGET_DIR and
# ~/.cargo/config.toml [build].target-dir).
TARGET_DIR="$(cargo metadata --no-deps --format-version 1 2>/dev/null \
  | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])' 2>/dev/null \
  || echo "${CARGO_TARGET_DIR:-$REPO/target}")"

cargo build -p vectra-layer-viz --target wasm32-unknown-unknown
"$REPO/tools/wasm-bindgen/bin/wasm-bindgen" --target web \
  --out-dir crates/vectra-layer-viz/pkg \
  "$TARGET_DIR/wasm32-unknown-unknown/debug/vectra_layer_viz.wasm"

WOPT="$REPO/tools/binaryen/usr/bin/wasm-opt"
WASM=crates/vectra-layer-viz/pkg/vectra_layer_viz_bg.wasm
if [ -x "$WOPT" ]; then
  LD_LIBRARY_PATH="$REPO/tools/binaryen/usr/lib/aarch64-linux-gnu${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" \
    "$WOPT" "$WASM" -Oz -o "$WASM.tmp" && mv "$WASM.tmp" "$WASM"
  echo "wasm-opt -Oz applied: $(wc -c < "$WASM") bytes"
else
  echo "WARN: tools/binaryen missing (run tools/install.sh step 8) — wasm left unoptimized"
fi

mkdir -p "$REPO/viewer/pkg"
cp -f "$REPO"/crates/vectra-layer-viz/pkg/* "$REPO/viewer/pkg/"
echo "synced pkg -> crates/vectra-layer-viz/pkg/ and viewer/pkg/"
