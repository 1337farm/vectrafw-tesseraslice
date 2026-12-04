// Regression test: benchmark suite rewired in the native viewer.
// Guards the CLAIM-998/3 port in viewer/viewer_native.js from legacy
// main.js: sliceBenchmark (model+slicer server slice, tessera path renders
// live), runSlicerBenchmark (3-engine speed table), initBenchmarkSuite
// (catalog-driven selects). The gcode-engine path stays honest: no THREE
// tube renderer exists natively, so the artifact is download-only while the
// duration HUD still records server wall-time.
//
// Run: node viewer/tests/benchmark_wiring_test.js   (exit 0 = pass)
'use strict';
const fs = require('fs');
const path = require('path');

const js = fs.readFileSync(path.join(__dirname, '..', 'viewer_native.js'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { failures++; console.error('FAIL - ' + name); }
}

// All three ported functions exist
check('sliceBenchmark(modelId, slicerEngine) exists',
  /function sliceBenchmark\(modelId, slicerEngine\)/.test(js));
check('runSlicerBenchmark exists', /function runSlicerBenchmark\(\)/.test(js));
check('initBenchmarkSuite exists', /function initBenchmarkSuite\(\)/.test(js));
check('recordSliceDuration helper exists',
  /function recordSliceDuration\(durationS, engineLabel\)/.test(js));

// Server API parity with the legacy viewer
check('sliceBenchmark posts model+slicer to /api/slice/start',
  /\/api\/slice\/start\?model=.*slicer=/.test(js));
check('sliceBenchmark streams progress like sliceAndLoad',
  /streamSliceProgress\(sj\.job, label\)/.test(js));
check('runSlicerBenchmark posts /api/slice/benchmark',
  /\/api\/slice\/benchmark\?model=/.test(js));
check('initBenchmarkSuite fetches /api/slice/models catalog',
  /\/api\/slice\/models/.test(js));

// Native rendering path: tessera .vir renders live, gcode stays honest
check('tessera benchmark path renders via loadBytesAsModel',
  /loadBytesAsModel\(outName, t\.ab\)/.test(js));
check('gcode path is download-only, no fake render',
  /no native preview/.test(js));
check('no THREE dependency in the benchmark port',
  !/THREE\.[A-Za-z]|buildToolpathMeshes\(|parseGCode\(/.test(js));

// Buttons are wired (idempotent guards), suite boots with the viewer
check('btn-slice-benchmark wired with model+engine selects',
  /btn-slice-benchmark/.test(js) && /sel-slicer-engine/.test(js));
check('btn-benchmark-all-slicers wired to runSlicerBenchmark',
  /btn-benchmark-all-slicers/.test(js));
check('initBenchmarkSuite runs on DOMContentLoaded',
  /initBenchmarkSuite\(\);/.test(js));

if (failures) { console.error('benchmark_wiring: ' + failures + ' FAILURES'); process.exit(1); }
console.log('benchmark_wiring: all checks passed');
