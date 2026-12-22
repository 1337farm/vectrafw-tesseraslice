// Regression test: the viewer has a Slice button that uploads an STL to the
// local slice API (tools/serve.py) and loads the resulting .vir, while the
// benchy.vir default autoload is unchanged.
//
// Native port (CLAIM-1140): v1 viewer/main.js was deleted; the slice flow now
// lives in viewer_native.js (DOM + fetch only; WASM owns pixels). Checks pin
// the native wiring, the SSE streaming protocol, the error badge, and the
// pre-slice layer math (parseStlZBounds/estLayerCount).
//
// Run: node viewer/tests/slice_button_test.js   (exit 0 = pass)
'use strict';
const fs = require('fs');
const path = require('path');

const html = fs.readFileSync(path.join(__dirname, '..', 'index.html'), 'utf8');
const js = fs.readFileSync(path.join(__dirname, '..', 'viewer_native.js'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { failures++; console.error('FAIL - ' + name); }
}

check('index.html has #file-stl accepting .stl', /<input[^>]*id="file-stl"[^>]*accept="\.stl"/.test(html));
check('index.html has #btn-slice-benchy button', /id="btn-slice-benchy"/.test(html));
check('index.html keeps the .vir file picker', /id="file-picker"[^>]*accept="\.vir(,\.stl)?"/.test(html));
check('centered loading overlay removed from the view (no #loading-indicator)', !/loading-indicator|loading-text/.test(html));
check('no corner pill either (#slice-status fully removed)', !/slice-status/.test(html) && !/slice-status/.test(js));
check('native wires #file-stl change handler', /\$\('file-stl'\)[\s\S]*?addEventListener\('change'/.test(js));
check('file-stl change feeds the picked file to sliceAndLoad', /file-stl'\)[\s\S]*?sliceAndLoad\(f\)/.test(js));
check('native wires #btn-slice-benchy click handler', /\$\('btn-slice-benchy'\)[\s\S]*?addEventListener\('click'/.test(js));
check('benchy button slices the server default (sliceAndLoad(null))', /btn-slice-benchy'\)[\s\S]*?sliceAndLoad\(null\)/.test(js));
check('native starts streaming jobs via /api/slice/start', /\/api\/slice\/start\?/.test(js));
check('native follows SSE progress via EventSource /api/slice/progress?job=', /EventSource\('\/api\/slice\/progress\?job='/.test(js));
check('native downloads the .vir via /api/slice/result?job=', /\/api\/slice\/result\?job='/.test(js));
check('slice start announces via showLoading (Slicing <label>)', /function sliceAndLoad[\s\S]*?showLoading\('Slicing ' \+ label/.test(js));
check('progress events keep the badge on one line plus message', /showLoading\('Slicing ' \+ label \+ '\\n'/.test(js));
check('completion renders via loadBytesAsModel (WASM, no geometry reload)', /loadBytesAsModel\(\(sj\.out_name/.test(js));
check('direct .vir loads alias loadAndDisplayFile to the WASM loader', /loadAndDisplayFile = loadBytesAsModel/.test(js));
check('index.html has #btn-save-vir (download artifact only)', /id="btn-save-vir"/.test(html));
check('native wires #btn-save-vir download handler', /\$\('btn-save-vir'\)[\s\S]*?addEventListener\('click'/.test(js));
check('benchy default autoload kept (/target/benchy.vir fallback list)',
  /\/target\/benchy\.vir/.test(js) && /'benchy\.vir'/.test(js));
check('native updates #hud-file-name-pill on load', /\$\('hud-file-name-pill'\)/.test(js));
check('slice completion stamps the duration HUD (recordSliceDuration)', /recordSliceDuration\(dt/.test(js));
check('native has parseStlZBounds + estLayerCount (pre-slice layer math)',
  /function parseStlZBounds\(/.test(js) && /function estLayerCount\(/.test(js));
check('estLayerCount mirrors slicer formula ceil((zmax-zmin)/h), min 1',
  /Math\.max\(1, Math\.ceil\(\(zMax - zMin\) \/ h\)\)/.test(js));

// Slice failure badge: red dot + __statusError flag, cleared on next attempt.
check('showError sets __statusError and paints #paf-dot red',
  /function showError[\s\S]*?__statusError = true[\s\S]*?paf-dot[\s\S]*?#ff5555/.test(js));
check('sliceAndLoad failure path calls showError (no silent restore)',
  /catch \(err\) \{[\s\S]*?showError\('Slice failed/.test(js));
check('next attempt clears the stale error badge (clearError)',
  /function clearError[\s\S]*?__statusError = false/.test(js));
check('small-phone media query keeps the status badge inside 390px',
  /@media \(max-width: 480px\)[\s\S]*?#playback-active-feature[\s\S]*?max-width:\s*38vw;/.test(html));

// Playback Loop button (still DOM-owned in native).
check('index.html has #btn-loop-toggle in playback-bar',
  /<div id="playback-bar"[\s\S]*?id="btn-loop-toggle"[\s\S]*?<\/div>/.test(html));

// Functional: run the extracted helpers on the real benchy STL.
// benchy z range is exactly 0..48.0 mm -> ceil(48/0.228) = 211 layers.
const grab = (name) => {
  const start = js.indexOf('function ' + name + '(');
  if (start < 0) return null;
  let depth = 0, i = js.indexOf('{', start);
  if (i < 0) return null;
  for (; i < js.length; i++) {
    if (js[i] === '{') depth++;
    else if (js[i] === '}') { depth--; if (!depth) break; }
  }
  if (depth) return null;
  const src = js.slice(start, i + 1);
  return new Function(src + '; return ' + name + ';')();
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

// Functional: slicing badge is exactly two lines ("slicing" / model name).
const sbt = grab('sliceBadgeText');
check('sliceBadgeText exists and returns "slicing\\n<name without .stl>"',
  !!sbt && sbt('benchy.stl') === 'slicing\nbenchy' && sbt('My Model.STL') === 'slicing\nMy Model');
check('sliceBadgeText strips (server default) suffix cleanly',
  !!sbt && sbt('benchy.stl (server default)') === 'slicing\nbenchy' &&
  sbt('My Custom Model.stl (server default)') === 'slicing\nMy Custom Model');

if (failures) { console.error(failures + ' check(s) failed'); process.exit(1); }
console.log('PASS: viewer Slice flow streams via SSE and loads into WASM (native, CLAIM-1140)');
