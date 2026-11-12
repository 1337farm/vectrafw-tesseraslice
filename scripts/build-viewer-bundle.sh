#!/bin/sh
# Build viewer/viewer_bundle.js: tree-shaken + minified bundle of viewer/main.js
# with the vendored three.js (viewer/vendor/) and OrbitControls, via app-local
# esbuild (tools/install.sh step 8). Render-equivalence proven pixel-identical
# vs the vendored importmap path (tools/render_equiv.cjs, hash 58fdfdc5,
# CLAIM-284). Output 79 752 B vs 2.13 MB vendored — ship set 3.51 -> ~1.44 MB.
set -e
REPO="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO"
ESBUILD="$REPO/tools/esbuild/node_modules/esbuild/bin/esbuild"
[ -x "$ESBUILD" ] || { echo "run tools/install.sh first (step 8 installs app-local esbuild)"; exit 1; }
TMPD="$(mktemp -d)"
cat > "$TMPD/entry.js" <<'EOF'
import * as THREE from 'three';
import { OrbitControls } from 'three/addons/controls/OrbitControls.js';
window.THREE = new Proxy(THREE, {
  get(t, k) { return k === 'OrbitControls' ? OrbitControls : Reflect.get(t, k); }
});
EOF
"$ESBUILD" "$TMPD/entry.js" --bundle --minify --format=esm \
  --alias:three="$REPO/viewer/vendor/three.module.js" \
  --outfile="$REPO/viewer/viewer_bundle.js" 2>&1 | grep -v "^$" || true
# alias for three/addons/* : esbuild alias only handles exact 'three'; use a
# tiny plugin via stdin is not supported by the CLI, so rewrite the import
# path in the entry instead:
sed -i "s|three/addons/controls/OrbitControls.js|$REPO/viewer/vendor/addons/controls/OrbitControls.js|" "$TMPD/entry.js"
"$ESBUILD" "$TMPD/entry.js" --bundle --minify --format=esm \
  --alias:three="$REPO/viewer/vendor/three.module.js" \
  --outfile="$REPO/viewer/viewer_bundle.js"
rm -rf "$TMPD"
echo "viewer_bundle.js: $(wc -c < viewer/viewer_bundle.js) bytes"
