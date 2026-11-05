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
check('main.js posts STL uploads to /api/slice?name=', /fetch\('\/api\/slice\?name='/.test(js));
check('main.js can slice the server default (default=benchy)', /\/api\/slice\?default=benchy/.test(js));
check('slice result is loaded via loadAndDisplayFile', /sliceAndLoad[\s\S]*loadAndDisplayFile\(/.test(js));
check('benchy default autoload unchanged (/target/benchy.vir fallback list)',
  /\/target\/benchy\.vir/.test(js) && /'benchy\.vir'/.test(js));

if (failures) { console.error(failures + ' check(s) failed'); process.exit(1); }
console.log('PASS: viewer slice button wired, benchy default kept');
