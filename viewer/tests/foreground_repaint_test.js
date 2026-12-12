// Foreground re-present regression test (CLAIM-923 contract, ported to the
// native backend by CLAIM-1140 after the v1 main.js retirement): black canvas
// after minimize/restore.
//
// Static analysis of viewer/viewer_native.js source text — plain node, no browser.
// The restore-from-background black canvas happens when the compositor drops
// the drawing buffer while the tab is hidden/minimized and nothing
// re-presents it on return: the rAF loop is throttled while hidden and the
// native tick() early-outs when paused, so a foreground/restore handler must
// reconfigure the surface AND present synchronously — merely flagging state
// leaves the canvas black until the next incidental repaint.
//
// Contract asserted here (native wgpu backend equivalents of CLAIM-923):
//   (a) a 'pageshow' listener is registered;
//   (b) a 'visibilitychange' (or equivalent foreground handler) is
//       registered that triggers a present;
//   (c) at least one foreground/restore path presents synchronously via
//       viz_tick (not merely reconfiguring / flagging — the handler bodies
//       are searched);
//   (d) the restore path also reconfigures the surface (viz_resize via
//       sendViewportSize): a present on a dropped surface alone is not a
//       restore. (Replaces the WebGL-only 'webglcontextrestored' check —
//       wgpu surfaces have no context-loss event; reconfigure IS recovery.)
//
// Dropped from the v1 contract with justification: check (e) (boot plate
// present via renderViewportNow) is WebGL-buffer specific — the native boot
// owns its own veil/surface lifecycle through the wasm viz_init path, and
// porting a THREE plate-present assertion would gate native on v1 internals.
//
// Run: node viewer/tests/foreground_repaint_test.js   (exit 0 = pass)
'use strict';
const fs = require('fs');
const path = require('path');

const MAIN = path.join(__dirname, '..', 'viewer_native.js');

let raw;
try {
  raw = fs.readFileSync(MAIN, 'utf8');
} catch (e) {
  console.log('FAIL - cannot read viewer_native.js (v1 main.js is retired): ' + e.message);
  process.exit(1);
}

// Strip comments (string-aware) so commented-out code cannot fake a pass.
function stripComments(src) {
  let out = '';
  let i = 0;
  let quote = null;
  while (i < src.length) {
    const c = src[i];
    const n = src[i + 1];
    if (quote) {
      out += c;
      if (c === '\\') { out += (n === undefined ? '' : n); i += 2; continue; }
      if (c === quote) quote = null;
      i += 1;
      continue;
    }
    if (c === '"' || c === "'" || c === '`') { quote = c; out += c; i += 1; continue; }
    if (c === '/' && n === '/') { while (i < src.length && src[i] !== '\n') i += 1; continue; }
    if (c === '/' && n === '*') {
      i += 2;
      while (i < src.length && !(src[i] === '*' && src[i + 1] === '/')) i += 1;
      i += 2;
      continue;
    }
    out += c;
    i += 1;
  }
  return out;
}
const js = stripComments(raw);

let failures = 0;
function check(id, ok, detail) {
  if (ok) console.log(`ok   - ${id}: ${detail}`);
  else { console.log(`FAIL - ${id}: ${detail}`); failures += 1; }
}

function extractBraceBody(src, openIdx) {
  let depth = 0;
  let quote = null;
  for (let i = openIdx; i < src.length; i += 1) {
    const c = src[i];
    if (quote) {
      if (c === '\\') { i += 1; continue; }
      if (c === quote) quote = null;
      continue;
    }
    if (c === '"' || c === "'" || c === '`') { quote = c; continue; }
    if (c === '{') depth += 1;
    else if (c === '}') {
      depth -= 1;
      if (depth === 0) return src.slice(openIdx, i + 1);
    }
  }
  return null;
}

// Body/block of a function whose name match starts at defStart: balance the
// parameter list, then take the balanced '{...}' that follows.
function bodyAfterParams(defStart) {
  const open = js.indexOf('(', defStart);
  if (open < 0) return null;
  let depth = 0;
  let quote = null;
  let k = open;
  for (; k < js.length; k += 1) {
    const c = js[k];
    if (quote) {
      if (c === '\\') { k += 1; continue; }
      if (c === quote) quote = null;
      continue;
    }
    if (c === '"' || c === "'" || c === '`') { quote = c; continue; }
    if (c === '(') depth += 1;
    else if (c === ')') {
      depth -= 1;
      if (depth === 0) break;
    }
  }
  if (js[k] !== ')') return null;
  k += 1;
  while (k < js.length && /\s/.test(js[k])) k += 1;
  if (js[k] !== '{') return null;
  return extractBraceBody(js, k);
}

// Initializer text of a `const/let/var NAME = <expr>;` (bounded statement).
function initializerAfter(eqIdx) {
  let depth = 0;
  let quote = null;
  const start = eqIdx + 1;
  let k = start;
  for (; k < js.length && k - start < 8000; k += 1) {
    const c = js[k];
    if (quote) {
      if (c === '\\') { k += 1; continue; }
      if (c === quote) quote = null;
      continue;
    }
    if (c === '"' || c === "'" || c === '`') { quote = c; continue; }
    if (c === '(' || c === '[' || c === '{') depth += 1;
    else if (c === ')' || c === ']' || c === '}') depth -= 1;
    else if (c === ';' && depth === 0) break;
  }
  return js.slice(start, k);
}

// Resolve a handler referenced by bare name to its body/initializer text, so
// `addEventListener('x', onFoo)` indirection still counts as a handler path.
function findFunctionBody(name) {
  if (!/^[A-Za-z_$][\w$]*$/.test(name)) return null;
  const decl = new RegExp(`function\\s+${name}\\s*\\(`).exec(js);
  if (decl) {
    const b = bodyAfterParams(decl.index);
    if (b) return b;
  }
  const asg = new RegExp(`(?:const|let|var)\\s+${name}\\s*=`).exec(js);
  if (asg) return initializerAfter(js.indexOf('=', asg.index));
  const meth = new RegExp(`(?:^|[{;,\\s])${name}\\s*\\(`, 'g');
  let mm;
  while ((mm = meth.exec(js)) !== null) {
    const b = bodyAfterParams(mm.index + mm[0].length - 1);
    if (b) return b;
  }
  return null;
}

// A bare-identifier handler (`addEventListener('x', namedFn)` — the most
// idiomatic listener style) carries no call syntax, so resolve it to the
// named function body before walking; otherwise named handlers are invisible
// to both walkers below.
function resolveHandlerRoot(handlerSrc) {
  if (/^[A-Za-z_$][\w$]*$/.test(handlerSrc.trim())) {
    const body = findFunctionBody(handlerSrc.trim());
    if (body) return body;
  }
  return handlerSrc;
}
function scanListeners() {
  const out = [];
  const re = /addEventListener\s*\(\s*(['"])([^'"]*)\1/g;
  let m;
  while ((m = re.exec(js)) !== null) {
    let j = re.lastIndex;
    while (j < js.length && /\s/.test(js[j])) j += 1;
    if (js[j] !== ',') continue;
    j += 1;
    let depth = 1; // inside addEventListener(
    let quote = null;
    let k = j;
    for (; k < js.length && depth > 0; k += 1) {
      const c = js[k];
      if (quote) {
        if (c === '\\') { k += 1; continue; }
        if (c === quote) quote = null;
        continue;
      }
      if (c === '"' || c === "'" || c === '`') { quote = c; continue; }
      if (c === '(' || c === '[' || c === '{') depth += 1;
      else if (c === ')' || c === ']' || c === '}') depth -= 1;
    }
    out.push({ event: m[2], handler: js.slice(j, k - 1).trim() });
  }
  return out;
}
const listeners = scanListeners();
const byEvent = (n) => listeners.filter((l) => l.event === n);

const SYNC_RENDER_RE = /\bviz_tick\s*\(/;
const SURFACE_RECONFIG_RE = /viz_resize\s*\(|sendViewportSize\s*\(/;
const ANY_RENDER_TRIGGER_RE = /viz_tick\s*\(|viz_resize\s*\(|sendViewportSize\s*\(/;
function rendersSync(t) { return SYNC_RENDER_RE.test(t); }

const KEYWORDS = ('if,for,while,switch,catch,function,return,typeof,instanceof,in,of,new,' +
  'delete,void,await,yield,else,do,case,throw,with').split(',');
const SCHEDULERS = ['setTimeout', 'setInterval', 'requestAnimationFrame',
  'queueMicrotask', 'requestIdleCallback'];
const TRIGGER_SKIP = new Set(KEYWORDS.concat(SCHEDULERS));
// For the synchronous-present walk, surface reconfigure alone (viz_resize /
// sendViewportSize without viz_tick) must NOT count — the contract demands a
// synchronous viz_tick present.
const SYNC_SKIP = new Set(TRIGGER_SKIP);
SYNC_SKIP.add('requestRender');

// Follow one synchronous hop through named helpers: handler -> helper body.
// Deferred scheduling (setTimeout/rAF/...) is never followed.
function pathRendersSync(handlerSrc, maxDepth) {
  const seen = new Set();
  const root = resolveHandlerRoot(handlerSrc);
  const walk = (text, depth) => {
    if (rendersSync(text)) return true;
    if (depth <= 0) return false;
    const re = /([A-Za-z_$][\w$]*)\s*\(/g;
    let m;
    while ((m = re.exec(text)) !== null) {
      const name = m[1];
      if (SYNC_SKIP.has(name) || seen.has(name)) continue;
      seen.add(name);
      const body = findFunctionBody(name);
      if (body && walk(body, depth - 1)) return true;
    }
    return false;
  };
  return walk(root, maxDepth);
}

function pathTriggersRender(handlerSrc) {
  const root = resolveHandlerRoot(handlerSrc);
  if (ANY_RENDER_TRIGGER_RE.test(root)) return true;
  const re = /([A-Za-z_$][\w$]*)\s*\(/g;
  let m;
  const seen = new Set();
  while ((m = re.exec(root)) !== null) {
    const name = m[1];
    if (TRIGGER_SKIP.has(name) || seen.has(name)) continue;
    seen.add(name);
    const body = findFunctionBody(name);
    // Recurse one hop: handler -> helper -> render helper (e.g.
    // foregroundRepaint -> renderViewportNow -> renderer.render). Deferred
    // schedulers stay excluded via TRIGGER_SKIP at every level.
    if (body && (ANY_RENDER_TRIGGER_RE.test(body) || pathTriggersRender(body))) return true;
  }
  return false;
}

// `window.onfoo = ...` fallback: counts only if a render call follows nearby.
function assignFires(prop) {
  const m = new RegExp(`\\bon${prop}\\s*=`).exec(js);
  if (!m) return false;
  return /render/i.test(js.slice(m.index, m.index + 800));
}

console.log('--- CLAIM-1140 foreground re-present contract (static analysis of viewer_native.js, ported from CLAIM-923/main.js) ---');

// (a) pageshow listener registered.
const pageshow = byEvent('pageshow');
const onPageShow = /\bonpageshow\s*=/.test(js);
check('(a) pageshow listener registered',
  pageshow.length > 0 || onPageShow,
  pageshow.length > 0 ? `${pageshow.length} addEventListener('pageshow') registration(s)` :
    onPageShow ? 'via onpageshow assignment' :
      "no addEventListener('pageshow') or onpageshow assignment found");

// (b) visibilitychange (or equivalent foreground handler) triggering a render.
const VIS_EQUIV = ['visibilitychange', 'focus', 'focusin', 'resume', 'foreground'];
const visCandidates = listeners.filter((l) => VIS_EQUIV.includes(l.event));
const visFiring = visCandidates.filter((l) => pathTriggersRender(l.handler));
const visAssign = assignFires('visibilitychange') || assignFires('focus');
check('(b) visibilitychange (or equivalent foreground) handler triggers a render',
  visFiring.length > 0 || visAssign,
  visCandidates.length === 0 && !visAssign ? 'no visibilitychange/focus/resume/foreground listener found' :
    visFiring.length > 0 ?
      `${visFiring.map((l) => `'${l.event}'`).join(', ')} handler(s) trigger a render` :
      `listener(s) present (${visCandidates.map((l) => `'${l.event}'`).join(', ')}) but none trigger a render`);

// (c) at least one foreground/restore path presents synchronously.
const FOREGROUND_EVENTS = ['pageshow', 'visibilitychange', 'focus', 'resume',
  'foreground'];
const restorePaths = listeners.filter((l) => FOREGROUND_EVENTS.includes(l.event));
const syncPaths = restorePaths.filter((l) => pathRendersSync(l.handler, 3));
check('(c) foreground/restore path calls viz_tick synchronously',
  syncPaths.length > 0,
  syncPaths.length > 0 ?
    `${syncPaths.map((l) => `'${l.event}'`).join(', ')} handler path(s) call viz_tick synchronously` :
    restorePaths.length === 0 ? 'no foreground/restore listeners registered at all' :
      `foreground/restore handler(s) (${restorePaths.map((l) => `'${l.event}'`).join(', ')})` +
      ' only reconfigure the surface - no synchronous viz_tick present');

// (d) the restore path reconfigures the surface (native recovery mechanism).
const restoredSync = restorePaths.filter((l) => {
  const root = resolveHandlerRoot(l.handler);
  if (SURFACE_RECONFIG_RE.test(root)) return true;
  const re = /([A-Za-z_$][\w$]*)\s*\(/g;
  let m;
  const seen = new Set();
  while ((m = re.exec(root)) !== null) {
    const name = m[1];
    if (TRIGGER_SKIP.has(name) || seen.has(name)) continue;
    seen.add(name);
    const body = findFunctionBody(name);
    if (body && SURFACE_RECONFIG_RE.test(body)) return true;
  }
  return false;
});
check("(d) restore path reconfigures the surface (viz_resize/sendViewportSize)",
  restorePaths.length > 0 && restoredSync.length > 0,
  restorePaths.length === 0 ? "no foreground/restore listener found" :
    restoredSync.length > 0 ? "restore handler path reconfigures the surface" :
      "restore handler presents without reconfiguring - dropped surfaces stay dropped");

if (failures > 0) {
  console.log(`FAIL: foreground re-present contract NOT met (${failures} assertion(s) failed) - black canvas after minimize/restore still possible`);
  process.exit(1);
}
console.log('PASS: foreground re-present contract met - restore paths reconfigure + present synchronously');
