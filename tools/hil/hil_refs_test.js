// Regression test: hil.html must have no dangling references to the deleted
// System Architecture & Bus Data Flow Visualizer (viewer/arch_visualizer.js,
// removed in 209ab41 / CLAIM-161). The consumer (tools/hil/hil.html) was moved
// verbatim by `git mv` with zero edits, so it kept loading a 404 and rendering
// a dead Tab 2. This pins the completed removal:
//   - no arch_visualizer / VectraArchitectureVisualizer / archVis refs
//   - no dead tab (tab-btn-dataflow / view-dataflow / cv-arch / arch-inspector)
//   - tab buttons <-> tab views in sync
//   - every <script src> resolves to a file on disk; hil.wasm present
//   - every getElementById target exists as an id in the markup
//
// Run: node tools/hil/hil_refs_test.js   (exit 0 = pass)
'use strict';
const fs = require('fs');
const path = require('path');

const hilDir = __dirname;
const htmlPath = path.join(hilDir, 'hil.html');
async function main() {
const html = await fs.promises.readFile(htmlPath, 'utf8');

let pass = 0, fail = 0;
const assert = (c, m) => { if (c) { pass++; console.log('ok   - ' + m); } else { fail++; console.error('FAIL - ' + m); } };

// 1) Deleted feature absent from public interface + all conditional paths.
const deadRefs = [
  'arch_visualizer',
  'VectraArchitectureVisualizer',
  'archVis',
  'tab-btn-dataflow',
  'view-dataflow',
  'cv-arch',
  'arch-inspector',
  'grid-dataflow',
];
for (const r of deadRefs) {
  assert(!html.includes(r), `no residual reference to "${r}"`);
}

// 2) Tab buttons <-> tab views in sync (2 tabs: hil, pipeline).
const tabBtns = [...html.matchAll(/id="(tab-btn-[^"]+)"/g)].map((m) => m[1]).sort();
const tabViews = [...html.matchAll(/id="(view-[^"]+)"/g)].map((m) => m[1]).sort();
assert(tabBtns.length === 2, `exactly 2 tab buttons (got ${tabBtns.length}: ${tabBtns.join(',')})`);
assert(tabViews.length === 2, `exactly 2 tab views (got ${tabViews.length}: ${tabViews.join(',')})`);
const wantBtns = ['tab-btn-hil', 'tab-btn-pipeline'].sort();
const wantViews = ['view-hil', 'view-pipeline'].sort();
assert(JSON.stringify(tabBtns) === JSON.stringify(wantBtns), `tab buttons are hil+pipeline (got ${tabBtns.join(',')})`);
assert(JSON.stringify(tabViews) === JSON.stringify(wantViews), `tab views are hil+pipeline (got ${tabViews.join(',')})`);

// 3) Every <script src> resolves to a file on disk (no missing dependency).
const srcs = [...html.matchAll(/<script[^>]*src="([^"]+)"/g)].map((m) => m[1]);
for (const s of srcs) {
  const p = path.join(hilDir, s);
  assert(fs.existsSync(p), `<script src="${s}"> exists on disk`);
}
assert(srcs.length === 0, `hil.html loads zero external <script src> (got ${srcs.length})`);

// 4) WASM dependency pinned: inline fetch('hil.wasm') must resolve.
assert(fs.existsSync(path.join(hilDir, 'hil.wasm')), 'hil.wasm exists on disk');
assert(/fetch\('hil\.wasm'\)/.test(html), "inline fetch('hil.wasm') present");

// 5) Every getElementById target exists as an id in the markup (null-element class).
const ids = new Set([...html.matchAll(/id="([^"]+)"/g)].map((m) => m[1]));
const refs = new Set([...html.matchAll(/getElementById\('([^']+)'\)/g)].map((m) => m[1]));
for (const m of html.matchAll(/getElementById\("([^"]+)"\)/g)) refs.add(m[1]);
const missing = [...refs].filter((r) => !ids.has(r));
assert(missing.length === 0, `all ${refs.size} getElementById refs exist in markup (missing: ${JSON.stringify(missing)})`);

console.log(`--- ${pass} passed, ${fail} failed ---`);
if (fail) process.exit(1);
console.log('PASS: hil.html has no dangling references to deleted arch_visualizer.js');
}
main().catch((err) => { console.error(err); process.exit(1); });
