/* Unit tests for viewer/shots_local.js (zero-server GitHub Pages snapshot gallery & LLM export). */
'use strict';
const assert = require('assert');
const fs = require('fs');
const path = require('path');
const vm = require('vm');

const VIEWER_DIR = path.join(__dirname, '..');
const REPO_DIR = path.join(VIEWER_DIR, '..');
const src = fs.readFileSync(path.join(VIEWER_DIR, 'shots_local.js'), 'utf8');
const html = fs.readFileSync(path.join(VIEWER_DIR, 'index.html'), 'utf8');
const nativeJs = fs.readFileSync(path.join(VIEWER_DIR, 'viewer_native.js'), 'utf8');
const buildSh = fs.readFileSync(path.join(REPO_DIR, 'scripts', 'build-gh-pages.sh'), 'utf8');

// 1. Wiring checks
assert.ok(/src="\.\/shots_local\.js(?:\?v=\d+)?"/.test(html), 'viewer/index.html must load ./shots_local.js');
assert.ok(buildSh.includes('shots_local.js'), 'scripts/build-gh-pages.sh must copy shots_local.js');
assert.ok(nativeJs.includes('window.__shotsLocal.saveShot'), 'viewer_native.js must fallback to __shotsLocal.saveShot');
assert.ok(nativeJs.includes('window.__shotsLocal.openGallery'), 'viewer_native.js must fallback to __shotsLocal.openGallery');

// 2. Functional checks in isolated VM with mocked localStorage
const store = new Map();
const sandbox = {
  window: {},
  localStorage: {
    getItem: (k) => (store.has(k) ? store.get(k) : null),
    setItem: (k, v) => store.set(k, String(v)),
  },
  console,
  setTimeout,
  clearTimeout,
};
vm.runInNewContext(src, sandbox);
const api = sandbox.window.__shotsLocal;
assert.ok(api, 'window.__shotsLocal must be exposed');

const sample = {
  id: 'viewer-snapshot-2026-12-25-page-1.png',
  ts: '2026-12-25T17:00:00.000Z',
  source: 'local-storage',
  w: 1280,
  h: 720,
  caption: 'Stringing artifact on seam </script><img src=x onerror=alert(1)>',
  notes: [
    { type: 'pin', x: 320, y: 180, color: '#e11d48', text: 'Blob at Z=4.2mm <test>' },
    { type: 'rect', x: 100, y: 200, w: 140, h: 90, color: '#d97706', text: 'Under-extrusion zone' },
    { type: 'pen', color: '#2563eb', points: [{ x: 10, y: 20 }, { x: 30, y: 40 }] },
  ],
  dataUrl: 'data:image/png;base64,iVBORw0KGgo=',
};

// localStorage roundtrip
store.set(api.STORAGE_KEY, JSON.stringify([sample]));
assert.strictEqual(api.list().length, 1);
assert.strictEqual(api.get(sample.id).w, 1280);
assert.strictEqual(api.saveNotes(sample.id, sample.notes, 'Updated caption').ok, true);
assert.strictEqual(api.get(sample.id).caption, 'Updated caption');

// Prompt generation
const prompt = api.buildPrompt(sample);
assert.ok(prompt.includes('TesseraSlice Viewer Snapshot Review'));
assert.ok(prompt.includes('1280x720 px'));
assert.ok(prompt.includes('Blob at Z=4.2mm <test>'));
assert.ok(prompt.includes('Under-extrusion zone'));

// HTML bundle generation (embedded base64 image + JSON + Copy Prompt + XSS escape)
const bundle = api.buildMarkedUpHtml(sample, sample.dataUrl);
assert.ok(bundle.includes('src="data:image/png;base64,iVBORw0KGgo="'));
assert.ok(bundle.includes('<script type="application/json" id="tesseraslice-shot-data">'));
assert.ok(bundle.includes('Copy Prompt'));
assert.ok(!bundle.includes('</script><img src=x'));
assert.ok(bundle.includes('Blob at Z=4.2mm &lt;test&gt;'));

// Delete & clear
api.remove(sample.id);
assert.strictEqual(api.list().length, 0);
store.set(api.STORAGE_KEY, JSON.stringify([sample]));
api.clearAll();
assert.strictEqual(api.list().length, 0);

console.log('PASS: shots_local_test.js (all checks green)');
