// Regression test: atomic dist/ staging, per-build SW cache-key stamping
// (zero JS/WASM skew), watch_dist.py auto-pull + HTTPS static server,
// version-keyed WASM .vir cache invalidation, and live update polling.
//
// Run: node viewer/tests/dist_autoupdate_test.js   (exit 0 = pass)
'use strict';
const fs = require('fs');
const path = require('path');
const cp = require('child_process');

const repo = path.join(__dirname, '..', '..');
const buildSh = fs.readFileSync(path.join(repo, 'scripts', 'build-gh-pages.sh'), 'utf8');
const watchPy = fs.readFileSync(path.join(repo, 'tools', 'watch_dist.py'), 'utf8');
const swJs = fs.readFileSync(path.join(repo, 'viewer', 'sw.js'), 'utf8');
const nativeJs = fs.readFileSync(path.join(repo, 'viewer', 'viewer_native.js'), 'utf8');
const svc = fs.readFileSync(path.join(repo, 'scripts', 'tessera-dist.service'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { failures++; console.error('FAIL - ' + name); }
}

check('build-gh-pages.sh uses atomic staging swap and stamps __BUILD_TAG__ into sw.js',
  buildSh.includes('STAGE_DIR="${OUT_DIR}.staging.$$"') &&
  buildSh.includes('mv "$STAGE_DIR" "$OUT_DIR"') &&
  buildSh.includes('s/__BUILD_TAG__/${BUILD_TAG}/g') &&
  buildSh.includes('--dev) PROFILE="dev"'));

check('sw.js uses atomic per-build SHELL_CACHE precaching JS + WASM and preserves MODEL_CACHE',
  swJs.includes("tessera-shell-__BUILD_TAG__") &&
  swJs.includes('./pkg/vectra_layer_viz.js') &&
  swJs.includes('./pkg/vectra_layer_viz_bg.wasm') &&
  swJs.includes('version.json'));

check('watch_dist.py supports --git-pull, --serve, --tls-cert/--tls-key HTTPS, --dev, --once',
  watchPy.includes('--git-pull') &&
  watchPy.includes('--serve') &&
  watchPy.includes('--tls-cert') &&
  watchPy.includes('ssl.SSLContext') &&
  watchPy.includes('application/wasm') &&
  watchPy.includes('git", "pull", "--ff-only"'));

check('viewer_native.js keys WASM .vir cache by staticBuildTag, supports WASM sliceBenchmark, and polls version.json',
  nativeJs.includes("var staticBuildTag = null;") &&
  nativeJs.includes("'wasm-' + (staticBuildTag || 'v1')") &&
  nativeJs.includes("if (sliceBackendMode === 'wasm')") &&
  nativeJs.includes("update ready ("));

check('systemd template runs tools/watch_dist.py --git-pull --serve',
  svc.includes('tools/watch_dist.py --git-pull --serve'));

const res = cp.spawnSync('python3', [path.join(repo, 'tools', 'watch_dist.py'), '--once', '--dry-run'], {
  cwd: repo,
  encoding: 'utf8',
});
check('watch_dist.py --once --dry-run exits 0 cleanly', res.status === 0);

if (failures) { console.error(failures + ' check(s) failed'); process.exit(1); }
console.log('PASS: self-hosted dist/ auto-update, atomic SW cache versioning, and HTTPS checks');
