// Regression test: the header build stamp is lockstep — server/slicer commit
// AND viewer asset hash, each with its own local time, read from the same
// live tree in one /api/version request (CLAIM-1156). The old stamp froze at
// server startup (commit time only), so a stale daemon or dirty tree showed
// an old time and hid viewer-asset drift.
//
// Run: node viewer/tests/version_lockstep_test.js   (exit 0 = pass)
'use strict';
const fs = require('fs');
const path = require('path');

const js = fs.readFileSync(path.join(__dirname, '..', 'viewer_native.js'), 'utf8');
const serve = fs.readFileSync(path.join(__dirname, '..', '..', 'tools', 'serve.py'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { failures++; console.error('FAIL - ' + name); }
}

// 1. Server: /api/version answers live (not the startup-frozen snapshot).
check('serve.py routes /api/version to _live_version()',
  /"\/api\/version\"/.test(serve) && serve.includes('_live_version()'));
check('startup BUILD_VERSION kept as the degrade fallback',
  serve.includes('BUILD_VERSION') && /return dict\(BUILD_VERSION\)/.test(serve));
check('git side still derived via rev-parse with unknown fallback',
  serve.includes('rev-parse') && serve.includes('"unknown"'));

// 2. Server: viewer half is a content hash over the served viewer assets.
check('viewer hash covers viewer/index.html + viewer/viewer_native.js',
  serve.includes('VIEWER_STAMP_FILES') &&
  serve.includes('"viewer/index.html"') &&
  serve.includes('"viewer/viewer_native.js"'));
check('viewer hash is sha256 (stdlib hashlib)',
  serve.includes('hashlib.sha256()'));
check('viewer half ships viewer + viewer_built_utc keys',
  serve.includes('"viewer"') && serve.includes('"viewer_built_utc"'));
check('viewer time reuses the commit UTC shape (one viewer formatter)',
  (serve.match(/%Y-%m-%d %H:%M UTC/g) || []).length >= 2);

// 3. Viewer: pure formatBuildStamp composes both halves, degrades cleanly.
check('formatBuildStamp helper ships in viewer_native.js',
  /function formatBuildStamp\(v\)/.test(js));
check('stamp path still formats the commit via fmtBuildLocal(v.built_utc)',
  /fmtBuildLocal\(v\.built_utc\)/.test(js));
const mB = js.match(/function formatBuildStamp\(v\) \{[\s\S]*?\n  \}/);
const mF = js.match(/function fmtBuildLocal\(utcStr\) \{[\s\S]*?\n  \}/);
check('formatBuildStamp source is extractable for eval', !!mB && !!mF);
if (mB && mF) {
  const fmt = new Function(mF[0] + '\n' + mB[0] + '\nreturn formatBuildStamp;')();
  const full = fmt({ commit: '681aeec', dirty: true,
    built_utc: '2026-12-13 23:37 UTC',
    viewer: 'a1b2c3d4e5f6', viewer_built_utc: '2026-12-14 02:05 UTC' });
  console.log('      full stamp: ' + full);
  check('full stamp carries the server commit + dirty star',
    full.indexOf('g681aeec*') === 0);
  check('full stamp carries the viewer hash', full.includes('ui a1b2c3d4e5f6'));
  check('full stamp carries two 12-hour times',
    (full.match(/ (AM|PM) /g) || []).length === 2);
  const base = fmt({ commit: '681aeec', built_utc: '2026-12-13 23:37 UTC' });
  check('missing viewer fields degrade to the commit-only stamp',
    base.indexOf('g681aeec · ') === 0 && base.indexOf('ui ') === -1);
  const unk = fmt({ commit: '681aeec', built_utc: '2026-12-13 23:37 UTC',
    viewer: 'unknown', viewer_built_utc: 'unknown' });
  check('unknown viewer hash degrades (never renders "unknown" as a hash)',
    unk.indexOf('ui ') === -1 && unk.includes('681aeec'));
  check('garbage input never throws, returns a string',
    typeof fmt(null) === 'string' && typeof fmt({}) === 'string');
}

if (failures) { console.error('FAILURES: ' + failures); process.exit(1); }
console.log('version_lockstep: all checks passed');
