// Regression test: every DOM id referenced from viewer/main.js must exist in
// viewer/index.html. Catches the "Cannot set properties of null" class of
// runtime errors (e.g. JS still referencing an element that was removed from
// the markup) deterministically, without a browser.
//
// Run: node viewer/tests/dom_refs_test.js   (exit 0 = pass)
'use strict';
const fs = require('fs');
const path = require('path');

const html = fs.readFileSync(path.join(__dirname, '..', 'index.html'), 'utf8');
const mainJs = fs.readFileSync(path.join(__dirname, '..', 'main.js'), 'utf8');

function collectRefs(src) {
  const refs = new Set();
  for (const m of src.matchAll(/getElementById\('([^']+)'\)/g)) refs.add(m[1]);
  for (const m of src.matchAll(/querySelector(?:All)?\('#([^']+)'\)/g)) refs.add(m[1]);
  for (const m of src.matchAll(/\$\('([^']+)'\)/g)) refs.add(m[1]);
  return refs;
}

const mainRefs = collectRefs(mainJs);
const refs = new Set(mainRefs);

// CLAIM-955 cutover: the native entry (viewer_native.js) uses the same $()
// id-alias, so gate it too when present. Union keeps legacy main.js coverage
// green while covering the native entry.
let nativeCount = 0;
const nativePath = path.join(__dirname, '..', 'viewer_native.js');
if (fs.existsSync(nativePath)) {
  const nativeRefs = collectRefs(fs.readFileSync(nativePath, 'utf8'));
  nativeCount = nativeRefs.size;
  for (const r of nativeRefs) refs.add(r);
}

const ids = new Set([...html.matchAll(/id="([^"]+)"/g)].map((m) => m[1]));

const missing = [...refs].filter((r) => !ids.has(r));
if (missing.length) {
  console.error('FAIL - main.js+viewer_native.js references ids missing from index.html: ' + JSON.stringify(missing));
  process.exit(1);
}
console.log(`ok   - all ${refs.size} DOM id refs (main.js: ${mainRefs.size}, viewer_native.js: ${nativeCount}) exist in index.html (${ids.size} ids)`);
// CLAIM-1116: the hardcoded vNNN superscript is retired. The header carries
// a live build identity (git short hash + commit UTC from /api/version) as
// its own third line, so a phone screenshot proves which build rendered it.
const serve1116 = fs.readFileSync(path.join(__dirname, '..', '..', 'tools', 'serve.py'), 'utf8');
const native1116 = fs.readFileSync(nativePath, 'utf8');
let fails1116 = 0;
function check1116(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { console.error('FAIL - ' + name); fails1116++; }
}
check1116('header third line carries id=build-version (native stamps it)',
  /<div class="build-line" id="build-version"/.test(html));
check1116('no version string left inside the h1 title (it truncated there)',
  !/<h1>[^<]*<span/.test(html) && !/version-exp/.test(html));
check1116('native fetches /api/version and stamps build-version',
  native1116.includes('/api/version') && native1116.includes("$('build-version')"));
check1116('serve.py routes GET /api/version', serve1116.includes('"/api/version"'));
check1116('native falls back to the local file timestamp when the API is missing (never "…")',
  native1116.includes('stampFallback') && native1116.includes('document.lastModified'));
check1116('serve.py build identity is git-derived with an unknown fallback',
  serve1116.includes('BUILD_VERSION') && serve1116.includes('rev-parse') && serve1116.includes('"unknown"'));
if (fails1116) process.exit(1);

console.log('PASS: no dangling DOM references (null-element error class blocked)');