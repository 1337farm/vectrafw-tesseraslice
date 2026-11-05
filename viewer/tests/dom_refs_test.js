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
const js = fs.readFileSync(path.join(__dirname, '..', 'main.js'), 'utf8');

const ids = new Set([...html.matchAll(/id="([^"]+)"/g)].map((m) => m[1]));
const refs = new Set();
for (const m of js.matchAll(/getElementById\('([^']+)'\)/g)) refs.add(m[1]);
for (const m of js.matchAll(/querySelector(?:All)?\('#([^']+)'\)/g)) refs.add(m[1]);

const missing = [...refs].filter((r) => !ids.has(r));
if (missing.length) {
  console.error('FAIL - main.js references ids missing from index.html: ' + JSON.stringify(missing));
  process.exit(1);
}
console.log(`ok   - all ${refs.size} DOM id refs in main.js exist in index.html (${ids.size} ids)`);
console.log('PASS: no dangling DOM references (null-element error class blocked)');
