// Regression test: client-side WASM slicer worker, Service Worker STL caching,
// IndexedDB STL cache, and static GitHub Pages auto-fallback.
//
// Run: node viewer/tests/client_slicer_test.js   (exit 0 = pass)
'use strict';
const fs = require('fs');
const path = require('path');

const repo = path.join(__dirname, '..', '..');
const html = fs.readFileSync(path.join(repo, 'viewer', 'index.html'), 'utf8');
const nativeJs = fs.readFileSync(path.join(repo, 'viewer', 'viewer_native.js'), 'utf8');
const slicerWorker = fs.readFileSync(path.join(repo, 'viewer', 'slicer_worker.js'), 'utf8');
const sw = fs.readFileSync(path.join(repo, 'viewer', 'sw.js'), 'utf8');
const webRs = fs.readFileSync(path.join(repo, 'crates', 'vectra-layer-viz', 'src', 'web.rs'), 'utf8');
const pagesYml = fs.readFileSync(path.join(repo, 'scripts', 'github-pages.workflow.yml'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { failures++; console.error('FAIL - ' + name); }
}

check('web.rs exports viz_worker_slice_stl via wasm_bindgen',
  /pub fn viz_worker_slice_stl\(/.test(webRs) &&
  webRs.includes('run_stl_to_vectra_ir_slice_job_streaming'));

check('slicer_worker.js loads ./pkg/vectra_layer_viz.js and calls viz_worker_slice_stl',
  slicerWorker.includes('./pkg/vectra_layer_viz.js') &&
  slicerWorker.includes('viz_worker_slice_stl') &&
  slicerWorker.includes('[virBuffer]'));

check('sw.js bypasses /api/* and uses cache-first for STL/VIR models',
  sw.includes("url.pathname.startsWith('/api/')") &&
  sw.includes('isModelAsset') &&
  sw.includes('MODEL_CACHE'));

check('index.html registers ./sw.js and respects __staticClientMode on /api/log',
  html.includes("serviceWorker.register('./sw.js')") &&
  html.includes('window.__staticClientMode'));

check('viewer_native.js upgrades IDB to v2 with stls store + idbStlGet/idbStlPut',
  nativeJs.includes("IDB_STL_STORE = 'stls'") &&
  nativeJs.includes('indexedDB.open(IDB_NAME, 2)') &&
  nativeJs.includes('function idbStlGet(') &&
  nativeJs.includes('function idbStlPut('));

check('viewer_native.js auto-switches to slicer_worker.js in static mode and falls back /api/version -> ./version.json',
  nativeJs.includes("new Worker('./slicer_worker.js'") &&
  nativeJs.includes("sliceBackendMode = 'wasm'") &&
  nativeJs.includes("fetch('./version.json'"));

check('GitHub Pages workflow builds and deploys dist/',
  pagesYml.includes('scripts/build-gh-pages.sh dist') &&
  pagesYml.includes('actions/deploy-pages@v4'));

if (failures) { console.error(failures + ' check(s) failed'); process.exit(1); }
console.log('PASS: client-side WASM slicer, STL caching, Service Worker, and GitHub Pages wiring');
