// Regression test: the viewer has a Slice button that uploads an STL to the
// local slice API (tools/serve.py) and loads the resulting .vir, while the
// benchy.vir default autoload is unchanged.
//
// Run: node viewer/tests/slice_button_test.js   (exit 0 = pass)
'use strict';
const fs = require('fs');
const path = require('path');

const html = fs.readFileSync(path.join(__dirname, '..', 'index.html'), 'utf8');
const js = fs.readFileSync(path.join(__dirname, '..', 'main.js'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { failures++; console.error('FAIL - ' + name); }
}

check('index.html has #file-stl accepting .stl', /<input[^>]*id="file-stl"[^>]*accept="\.stl"/.test(html));
check('index.html has #btn-slice-benchy button', /id="btn-slice-benchy"/.test(html));
check('index.html keeps the .vir file picker', /id="file-picker"[^>]*accept="\.vir"/.test(html));
check('main.js wires #file-stl change handler', /getElementById\('file-stl'\)\.addEventListener\('change'/.test(js));
check('main.js wires #btn-slice-benchy click handler', /getElementById\('btn-slice-benchy'\)\.addEventListener\('click'/.test(js));
check('main.js starts streaming jobs via /api/slice/start', /\/api\/slice\/start\?/.test(js));
check('main.js follows SSE progress via EventSource /api/slice/progress?job=', /EventSource\('\/api\/slice\/progress\?job='/.test(js));
check('main.js downloads the .vir via /api/slice/result?job=', /\/api\/slice\/result\?job='/.test(js));
check('slice result is loaded via loadAndDisplayFile', /sliceAndLoad[\s\S]*loadAndDisplayFile\(/.test(js));
check('benchy default autoload unchanged (/target/benchy.vir fallback list)',
  /\/target\/benchy\.vir/.test(js) && /'benchy\.vir'/.test(js));
check('main.js has parseStlZBounds + estLayerCount + prepareForSlice (pre-slice layer math)',
  /function parseStlZBounds\(/.test(js) && /function estLayerCount\(/.test(js) && /function prepareForSlice\(/.test(js));
check('estLayerCount mirrors slicer formula ceil(max(zmax-zmin,h)/h), min 1',
  /Math\.max\(1, Math\.ceil\(Math\.max\(zMax - zMin, h\) \/ h\)\)/.test(js));

// Live rendering while slicing
check('main.js has beginLiveSlice + addStreamedLayer + streamRoleKey (live render path)',
  /function beginLiveSlice\(/.test(js) && /function addStreamedLayer\(/.test(js) && /function streamRoleKey\(/.test(js));
check('beginLiveSlice pre-allocates parsedLayers to the exact total layer count',
  /function beginLiveSlice[\s\S]*new Array\(totalLayers\)/.test(js));
check('addStreamedLayer renders the new layer immediately via buildToolpathMeshes',
  /function addStreamedLayer[\s\S]*buildToolpathMeshes\(li/.test(js));
check('progress stream feeds layer events into addStreamedLayer',
  /streamSliceProgress[\s\S]*addStreamedLayer\(ev\)/.test(js));
check('streamed moves convert spd mm/s -> f mm/min (* 60)',
  /\(m\[6\] \|\| 0\) \* 60\.0/.test(js));


// Functional: run the extracted helpers on the real benchy STL.
// benchy z range is exactly 0..48.0 mm -> ceil(48/0.228) = 211 layers (= actual .vir count).
const grab = (name) => {
  const m = js.match(new RegExp('function ' + name + '\\([\\s\\S]*?\\n\\}'));
  if (!m) return null;
  return new Function(m[0] + '; return ' + name + ';')();
};
const parseStlZBounds = grab('parseStlZBounds');
const estLayerCount = grab('estLayerCount');
if (parseStlZBounds && estLayerCount) {
  const buf = fs.readFileSync(path.join(__dirname, '..', '..', 'tests', 'fixtures', '3d_benchy.stl'));
  const ab = buf.buffer.slice(buf.byteOffset, buf.byteOffset + buf.byteLength);
  const zb = parseStlZBounds(ab);
  check('parseStlZBounds(benchy.stl) -> z 0..48', !!zb && zb.zMin === 0 && zb.zMax === 48);
  check('estLayerCount(benchy, h=0.228) === 211', estLayerCount(zb.zMin, zb.zMax, 0.228) === 211);
} else {
  check('parseStlZBounds/estLayerCount extractable', false);
}

const streamRoleKey = grab('streamRoleKey');
if (streamRoleKey) {
  const cases = [[0, 0, 'travel'], [0, 1, 'travel'], [1, 1, 'outerWall'], [2, 1, 'innerWall'],
                 [3, 1, 'solidSkin'], [4, 1, 'infill'], [5, 1, 'bridge'], [6, 1, 'infill'],
                 [7, 1, 'overhang'], [11, 1, 'innerWall'], [12, 1, 'innerWall']];
  check('streamRoleKey maps vir role codes (0 travel, 1-7, 11/12)',
    cases.every(([c, e, want]) => streamRoleKey(c, e) === want));
} else {
  check('streamRoleKey extractable', false);
}

if (failures) { console.error(failures + ' check(s) failed'); process.exit(1); }
console.log('PASS: viewer slice button wired (streaming + live layer render), benchy default kept, layer estimate exact');
