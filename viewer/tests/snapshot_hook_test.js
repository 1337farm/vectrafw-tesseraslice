'use strict';
// CLAIM-1010: viewer one-click snapshot into the /shots/ review server.
// Static, no browser needed.
//
// Run: node viewer/tests/snapshot_hook_test.js   (exit 0 = pass)
const fs = require('fs');
const path = require('path');

const html = fs.readFileSync(path.join(__dirname, '..', 'index.html'), 'utf8');
const native = fs.readFileSync(path.join(__dirname, '..', 'viewer_native.js'), 'utf8');
const serve = fs.readFileSync(path.join(__dirname, '..', '..', 'tools', 'serve.py'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { console.error('FAIL - ' + name); failures++; }
}

// 1. Snapshot button exists in the viewport topbar (after the height tabs).
check('snapshot button exists in index.html', html.includes('id="btn-shot-snapshot"'));
check('snapshot button lives inside #viewport-topbar',
  /id="viewport-topbar"[\s\S]*id="btn-shot-snapshot"/.test(html));
check('snapshot button documents the /shots/ target', /btn-shot-snapshot[\s\S]{0,200}\/shots\//.test(html));

// 2. Native wires it exactly once, on boot like every other wirer.
check('native defines wireSnapshot', native.includes('function wireSnapshot()'));
check('native calls wireSnapshot on DOMContentLoaded',
  /DOMContentLoaded[\s\S]*wireSnapshot\(\)/.test(native));
check('wireSnapshot is idempotent (nativeWired guard)',
  /btn-shot-snapshot[\s\S]*__nativeWired/.test(native));

// 3. Capture happens in the same task as the render: renderNow() first,
// then canvas.toBlob — the WebGPU drawing buffer is only valid until the
// task yields, so any await/fetch between them would blank the shot.
check('snapshot renders before capture', /renderNow\(\)[\s\S]*canvas\.toBlob/.test(native));
check('snapshot uploads field "shot" to /shots/upload',
  native.includes("'/shots/upload'") && native.includes("fd.append('shot'"));
check('snapshot asks for JSON and opens the saved frame in /shots/view',
  native.includes('application/json') && native.includes("'/shots/view?img='"));
check('snapshot guards wasm-not-ready and missing canvas',
  native.includes('wasm not ready') && native.includes('no canvas'));

// 4. Server: fetch() callers get {"img": name}; HTML form posts keep 303.
check('serve.py upload has an application/json branch',
  serve.includes('application/json') && /_json\(200, \{"img": cand\}\)/.test(serve));
check('serve.py keeps the 303 redirect for HTML forms',
  /_handle_shots_upload[\s\S]*_shots_redirect\(cand\)/.test(serve));

// 5. No remote URLs: the hook is same-origin only (AGENTS.md hard constraint).
var snapFn = (native.match(/function wireSnapshot[\s\S]*?\n  \}\n/) || [''])[0];
check('snapshot uploader body extracted', !!snapFn);
check('no remote http(s) URL in the snapshot path', !!snapFn && !/https?:\/\//.test(snapFn));

if (failures) process.exit(1);
console.log('PASS: viewer snapshot hook into /shots/ fenced (CLAIM-1010)');
