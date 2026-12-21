#!/usr/bin/env node
'use strict';
const assert = require('assert');
const fs = require('fs');
const path = require('path');

const repo = path.resolve(__dirname, '..', '..');
const html = fs.readFileSync(path.join(repo, 'viewer', 'index.html'), 'utf8');
const js = fs.readFileSync(path.join(repo, 'viewer', 'viewer_native.js'), 'utf8');
const buildSh = fs.readFileSync(path.join(repo, 'scripts', 'build-gh-pages.sh'), 'utf8');

const selMatch = html.match(/<select[^>]*id="sel-benchmark-model"[^>]*>([\s\S]*?)<\/select>/);
assert(selMatch, 'sel-benchmark-model dropdown must exist in viewer/index.html');
const opts = [...selMatch[1].matchAll(/<option\s+value="([^"]+)"/g)].map(m => m[1]);
assert(opts.length >= 10, `expected >=10 benchmark models, got ${opts.length}`);

for (const id of opts) {
  const stl = path.join(repo, 'tests', 'fixtures', 'benchmark_models', `${id}.stl`);
  assert(fs.existsSync(stl), `missing benchmark STL fixture: ${stl}`);
}

assert(buildSh.includes('tests/fixtures/benchmark_models'), 'build-gh-pages.sh must bundle benchmark_models/*.stl');
assert(js.includes('../tests/fixtures/benchmark_models/'), 'viewer_native.js must include benchmark_models fallback path');
console.log(`benchmark_models_test: all ${opts.length} benchmark STLs verified`);
