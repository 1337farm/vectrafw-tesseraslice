// Foreground re-present regression test (CLAIM-923): black canvas after
// minimize/restore.
//
// Static analysis of viewer/main.js source text — plain node, no browser.
// The restore-from-background black canvas happens when the compositor drops
// the drawing buffer while the tab is hidden/minimized and nothing
// re-presents it on return: the rAF loop is throttled while hidden, so a
// foreground/restore handler must call renderer.render(...) synchronously —
// merely flagging needsRender / calling requestRender() leaves the canvas
// black until the next incidental repaint.
//
// Contract asserted here:
//   (a) a 'pageshow' listener is registered;
//   (b) a 'visibilitychange' listener (or equivalent foreground handler) is
//       registered that triggers a render;
//   (c) at least one foreground/restore path calls renderer.render
//       synchronously (not merely setting needsRender / requestRender — the
//       handler bodies are searched);
//   (d) the webglcontextrestored handler path triggers a synchronous
//       renderer.render.
//
// Run: node viewer/tests/foreground_repaint_test.js   (exit 0 = pass)
'use strict';
const fs = require('fs');
const path = require('path');

const MAIN = path.join(__dirname, '..', 'main.js');

let raw;
try {
  raw = fs.readFileSync(MAIN, 'utf8');
} catch (e) {
  console.log('FAIL - cannot read viewer/main.js: ' + e.message);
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

const SYNC_RENDER_RE = /\brenderer\s*\.\s*render\s*\(/;
const SCENE_RENDER_RE = /\.\s*render\s*\(\s*scene\b/;
const ANY_RENDER_TRIGGER_RE = /renderer\s*\.\s*render\s*\(|requestRender\s*\(|needsRender/;
function rendersSync(t) { return SYNC_RENDER_RE.test(t) || SCENE_RENDER_RE.test(t); }

const KEYWORDS = ('if,for,while,switch,catch,function,return,typeof,instanceof,in,of,new,' +
  'delete,void,await,yield,else,do,case,throw,with').split(',');
const SCHEDULERS = ['setTimeout', 'setInterval', 'requestAnimationFrame',
  'queueMicrotask', 'requestIdleCallback'];
const TRIGGER_SKIP = new Set(KEYWORDS.concat(SCHEDULERS));
// For the synchronous-render walk, requestRender() (deferred flag-setter)
// must NOT count — the contract demands a synchronous renderer.render.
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

console.log('--- CLAIM-923 foreground re-present contract (static analysis of viewer/main.js) ---');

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

// (c) at least one foreground/restore path renders synchronously.
const FOREGROUND_EVENTS = ['pageshow', 'visibilitychange', 'focus', 'resume',
  'foreground', 'webglcontextrestored'];
const restorePaths = listeners.filter((l) => FOREGROUND_EVENTS.includes(l.event));
const syncPaths = restorePaths.filter((l) => pathRendersSync(l.handler, 3));
check('(c) foreground/restore path calls renderer.render synchronously',
  syncPaths.length > 0,
  syncPaths.length > 0 ?
    `${syncPaths.map((l) => `'${l.event}'`).join(', ')} handler path(s) call renderer.render synchronously` :
    restorePaths.length === 0 ? 'no foreground/restore listeners registered at all' :
      `foreground/restore handler(s) (${restorePaths.map((l) => `'${l.event}'`).join(', ')})` +
      ' only flag needsRender/requestRender - no synchronous renderer.render');

// (d) webglcontextrestored handler path renders synchronously.
const restored = byEvent('webglcontextrestored');
const restoredSync = restored.filter((l) => pathRendersSync(l.handler, 3));
check("(d) webglcontextrestored handler path renders synchronously",
  restored.length > 0 && restoredSync.length > 0,
  restored.length === 0 ? "no 'webglcontextrestored' listener found" :
    restoredSync.length > 0 ? "'webglcontextrestored' handler path calls renderer.render synchronously" :
      "'webglcontextrestored' handler only flags needsRender/requestRender - must call renderer.render synchronously");

// (e) CLAIM-1105: boot presents the build plate first, always. The DCL
// boot calls updateViewportSize() (setSize clears the GL buffer, wiping
// the module-eval plate present) then awaits the stream — the viewport
// stays black until the fetch resolves. The boot must present
// synchronously before the fetch starts.
const dclIdx = js.indexOf('DOMContentLoaded');
const bootSlice = dclIdx >= 0 ? js.slice(dclIdx, dclIdx + 1500) : '';
const bootOk = dclIdx >= 0
  && bootSlice.includes('renderViewportNow()')
  && bootSlice.indexOf('renderViewportNow()') < bootSlice.indexOf('fetchFileWithFallbacks');
check('(e) boot presents the plate synchronously before the stream fetch',
  bootOk,
  bootOk ? 'boot re-presents synchronously before fetchFileWithFallbacks' :
  dclIdx < 0 ? "no 'DOMContentLoaded' boot handler found" :
    !bootSlice.includes('renderViewportNow()') ? 'boot never re-presents after updateViewportSize (cleared buffer stays black until stream resolves)' :
      'boot re-present lands after the stream fetch starts');

if (failures > 0) {
  console.log(`FAIL: foreground re-present contract NOT met (${failures} assertion(s) failed) - black canvas after minimize/restore still possible`);
  process.exit(1);
}
console.log('PASS: foreground re-present contract met - restore paths re-present synchronously');
