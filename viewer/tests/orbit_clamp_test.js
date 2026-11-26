// Turntable-orbit regression test: rotation must orbit, never spin/tumble.
//
// Static analysis of viewer/main.js source text — plain node, no browser.
// Without polar limits a vertical drag swings the camera through the poles,
// where the OrbitControls azimuth solution flips and the camera visibly
// spins/rolls. The turntable contract pins:
//
//   (a) controls.minPolarAngle is set to a strictly positive floor
//       (camera can never reach polar 0 — the overhead pole — from orbit);
//   (b) controls.maxPolarAngle is set below PI (camera can never reach the
//       under-bed pole), past PI/2 so the bed can be inspected from
//       underneath (look up from below);
//   (c) min < max (otherwise OrbitControls rejects/ignores the clamp);
//   (d) camera.up stays (0,0,1): azimuth sweeps orbit level around the bed
//       instead of rolling the horizon;
//   (e) the pivot re-targets from a SCREEN-CENTER ray cast on gesture
//       start but NEVER snaps: a single-primary-pointer touch/pen
//       pointerdown parks the center-ray result as a DRIFT GOAL
//       (parkDriftGoal <- seatPivotAtNdc(0, 0)) and a per-frame drip
//       (driftStep, ~6%/frame, settles within 0.5mm) eases the pivot
//       there — an offset orbit that glides the model toward center. The
//       finger covers the grab point, so grab coords never feed the seat.
//       A second finger cancels the drift outright (OrbitControls owns the
//       pinch midpoint); mouse is untouched;
//   (f) an idle raycast re-anchor eases the pivot toward the MODEL hit:
//       three tiers inside-out — tier 1 exact center ray, tier 2 tight
//       rings to 0.30 NDC, tier 3 wide rings to 1.25 NDC (mesh-mean of
//       the visible bulk, lines only when no mesh seen, min-hit floor,
//       early-out); mesh beats line within a depth window; plate is never
//       a pick target; ground plane and default-depth are last-resort
//       fallbacks only — never the old orbit-depth-plane projection,
//       never the touch point;
//   (f) the cam-top preset does not park the camera exactly overhead
//       (polar 0), which OrbitControls.update() would snap to the clamp
//       floor on the next interaction — it must ride the clamp or target it.
//
// Run: node viewer/tests/orbit_clamp_test.js   (exit 0 = pass)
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

console.log('--- turntable-orbit contract (static analysis of viewer/main.js) ---');

// Numeric literal or `controls.minPolarAngle`-style expression evaluated to a
// multiple of PI. Supports: <num>, <num> * Math.PI, Math.PI / <num>.
function evalPiMultiple(expr) {
  const e = expr.trim();
  let m = /^([0-9.]+)\s*\*\s*Math\.PI$/.exec(e);
  if (m) return parseFloat(m[1]) * Math.PI;
  m = /^Math\.PI\s*\/\s*([0-9.]+)$/.exec(e);
  if (m) return Math.PI / parseFloat(m[1]);
  m = /^([0-9.]+)$/.exec(e);
  if (m) return parseFloat(m[1]);
  return null;
}

function assignedValue(prop) {
  const m = new RegExp(`controls\\s*\\.\\s*${prop}\\s*=\\s*([^;]+);`).exec(js);
  return m ? m[1].trim() : null;
}

const minExpr = assignedValue('minPolarAngle');
const maxExpr = assignedValue('maxPolarAngle');

const minVal = minExpr === null ? null : evalPiMultiple(minExpr);
const maxVal = maxExpr === null ? null : evalPiMultiple(maxExpr);

// (a) polar floor strictly positive.
check('(a) minPolarAngle set to a strictly positive floor',
  minExpr !== null && minVal !== null && minVal > 0,
  minExpr === null ? 'no controls.minPolarAngle assignment found' :
    minVal === null ? `unparseable expression: ${minExpr}` :
      `minPolarAngle = ${minExpr} (~${(minVal * 180 / Math.PI).toFixed(1)}°)`);

// (b) polar ceiling below PI (never the lower pole), past the horizon so
// underneath views are reachable.
check('(b) maxPolarAngle set below PI and past the horizon (underneath views)',
  maxExpr !== null && maxVal !== null && maxVal < Math.PI && maxVal > 0.5 * Math.PI,
  maxExpr === null ? 'no controls.maxPolarAngle assignment found' :
    maxVal === null ? `unparseable expression: ${maxExpr}` :
      `maxPolarAngle = ${maxExpr} (~${(maxVal * 180 / Math.PI).toFixed(1)}°)`);

// (c) floor below ceiling.
check('(c) minPolarAngle < maxPolarAngle',
  minVal !== null && maxVal !== null && minVal < maxVal,
  minVal === null || maxVal === null ? 'needs both parseable assignments' :
    `${(minVal * 180 / Math.PI).toFixed(1)}° < ${(maxVal * 180 / Math.PI).toFixed(1)}°`);

// (d) Z-up so azimuth sweeps stay level.
check('(d) camera.up stays (0,0,1)',
  /camera\s*\.\s*up\s*\.\s*set\s*\(\s*0\s*,\s*0\s*,\s*1\s*\)/.test(js),
  /camera\s*\.\s*up\s*\.\s*set\s*\(\s*0\s*,\s*0\s*,\s*1\s*\)/.test(js) ?
    'camera.up.set(0, 0, 1) present' : 'no camera.up.set(0, 0, 1) found');

// (e) gesture-start re-target with NO snap: the canvas pointerdown handler
// parks a DRIFT GOAL from a screen-center cast — single primary touch/pen
// pointer only — and a per-frame drip eases the pivot there (no jump).
// Touch grab coords must NOT feed the seat (the finger covers the grab
// point); the handler calls seatPivotAtNdc(0, 0) with no clientX/clientY
// NDC math. A second finger cancels the drift (pinch midpoint belongs to
// OrbitControls); mouse is untouched. Assigning target alone can never
// displace the camera mid-gesture anyway (update() derives its offset from
// position - target fresh; the rotate handler measures pixel deltas), so
// the first post-seat delta stays ~zero and the gesture orbits while the
// model glides to center.
(function () {
  const handlers = [];
  const re = /(canvas|document)\s*\.\s*addEventListener\s*\(\s*(['"])(pointerdown|touchstart)\2/g;
  let m;
  while ((m = re.exec(js)) !== null) {
    let j = re.lastIndex;
    while (j < js.length && /\s/.test(js[j])) j += 1;
    if (js[j] !== ',') continue;
    // balance to the end of the addEventListener( call
    let depth = 1, quote = null, k = j;
    for (; k < js.length && depth > 0; k += 1) {
      const c = js[k];
      if (quote) {
        if (c === '\\') { k += 1; continue; }
        if (c === quote) quote = null;
        continue;
      }
      if (c === '"' || c === "'" || c === '`') { quote = c; continue; }
      if (c === '(') depth += 1;
      else if (c === ')') depth -= 1;
    }
    handlers.push(js.slice(j, k - 1));
  }
  const grabSeat = handlers.filter((h) =>
    /seatPivotAtNdc\s*\(\s*0\s*,\s*0\s*\)/.test(h) &&
    /isPrimary/.test(h) &&
    /pointerType/.test(h) &&
    !/pointerType\s*!==\s*['"]mouse['"]/.test(h));
  const grabCoordsExcluded = grabSeat.every((h) => !/clientX|clientY/.test(h));
  const pinchSafe = handlers.filter((h) =>
    /seatPivotAtNdc/.test(h) && /isPrimary\s*===\s*false/.test(h));
  const planeFallback = /setFromNormalAndCoplanarPoint[\s\S]*intersectPlane/.test(js) &&
    /seatPivotAtNdc/.test(js);
  // No-snap: the seat path must park a drift goal (parkDriftGoal) and ease
  // it per-frame (driftStep lerp + settle gate) — never copy straight into
  // controls.target on the gesture path.
  const noSnap = /parkDriftGoal/.test(js) && /driftStep/.test(js) &&
    /DRIFT_RATE/.test(js) && /DRIFT_SETTLE_SQ/.test(js) &&
    !/seatPivotAtNdc[\s\S]{0,400}?controls\s*\.\s*target\s*\.\s*copy/.test(js);
  const noStaleReseat = !/seatPivot|centerHit\s*\.\s*copy|target\s*\.\s*copy\s*\(\s*centerHit/.test(
    handlers.filter((h) => !/seatPivotAtNdc/.test(h)).join('\n'));
  check('(e) gesture-start parks a drift goal from a screen-center cast (no snap, grab coords excluded, pinch cancels, mouse untouched)',
    grabSeat.length >= 1 && grabCoordsExcluded && pinchSafe.length >= 1 && planeFallback && noSnap && noStaleReseat,
    `${grabSeat.length} center-seat handler(s), grab coords ${grabCoordsExcluded ? 'excluded' : 'LEAKING INTO SEAT'}, pinch guard ${pinchSafe.length >= 1 ? 'present' : 'MISSING'}, ` +
    `plane-cast fallback ${planeFallback ? 'present' : 'MISSING'}, ` +
    `no-snap drift ${noSnap ? 'present' : 'MISSING'}, ` +
    `stale re-seat ${noStaleReseat ? 'absent' : 'STILL PRESENT'}`);
})();

// (f) idle raycast re-anchor: three tiers inside-out — tier 1 exact center
// ray, tier 2 tight rings to 0.30, tier 3 wide rings to 1.25 (mesh-mean of
// the visible bulk, min-hit floor); mesh beats line within a depth window;
// plate is never a pick target; ground plane and default-depth are last
// resorts.
check('(f) idle pivot anchor raycasts the model (3-tier search mesh-mean, plate excluded)',
  /__idlePivotAnchor/.test(js) &&
  /gestureActive/.test(js) &&
  /wideAreaSearch/.test(js) &&
  /MID_RING_RADII/.test(js) &&
  /WIDE_RING_RADII/.test(js) &&
  /WIDE_MIN_HITS/.test(js) &&
  /nearestModelPoint\(scratchNdc,\s*out\)/.test(js) &&
  !/pickTargets\.push\(bedGroup\)/.test(js) &&
  /MESH_DEPTH_WINDOW_MM/.test(js) &&
  /controls\s*\.\s*target\s*\.\s*lerp/.test(js),
  `idle hook ${/__idlePivotAnchor/.test(js) ? 'present' : 'MISSING'}, ` +
  `gesture gate ${/gestureActive/.test(js) ? 'present' : 'MISSING'}, ` +
  `tiered search ${/wideAreaSearch/.test(js) ? 'present' : 'MISSING'}, ` +
  `mid rings ${/MID_RING_RADII/.test(js) ? 'present' : 'MISSING'}, ` +
  `wide rings ${/WIDE_RING_RADII/.test(js) ? 'present' : 'MISSING'}, ` +
  `tier-1 exact ray ${/nearestModelPoint\(scratchNdc,\s*out\)/.test(js) ? 'present' : 'MISSING'}, ` +
  `plate pick ${/pickTargets\.push\(bedGroup\)/.test(js) ? 'STILL PRESENT' : 'excluded'}, ` +
  `mesh-wins window ${/MESH_DEPTH_WINDOW_MM/.test(js) ? 'present' : 'MISSING'}, ` +
  `eased lerp ${/controls\s*\.\s*target\s*\.\s*lerp/.test(js) ? 'present' : 'MISSING'}`);

// (g) cam-top preset must not park at polar 0 (exact overhead).
// Find the cam-top click handler body and reject a position.set(cx, cy, cz+K)
// directly on the camera (overhead pole), which update() would snap.
let topOk = false;
let topDetail = "no 'cam-top' click handler found";
const topIdx = js.indexOf("'cam-top'");
if (topIdx >= 0) {
  const arrow = js.indexOf('=>', topIdx);
  const brace = arrow >= 0 ? js.indexOf('{', arrow) : -1;
  if (brace >= 0) {
    let depth = 0;
    let quote = null;
    let k = brace;
    for (; k < js.length; k += 1) {
      const c = js[k];
      if (quote) {
        if (c === '\\') { k += 1; continue; }
        if (c === quote) quote = null;
        continue;
      }
      if (c === '"' || c === "'" || c === '`') { quote = c; continue; }
      if (c === '{') depth += 1;
      else if (c === '}') { depth -= 1; if (depth === 0) break; }
    }
    const body = js.slice(brace, k + 1);
    const overheadPark = /camera\s*\.\s*position\s*\.\s*set\s*\([^,]+,\s*[^,]+,\s*[^,+]+\+\s*[0-9.]+[^,)]*\)/.test(body) &&
      !/Math\.sin\s*\(\s*controls\s*\.\s*minPolarAngle/.test(body) &&
      !/Math\.sin\s*\(\s*pol/.test(body);
    if (!/camera\s*\.\s*position/.test(body)) {
      topDetail = 'cam-top handler sets no camera position (delegates to a preset fn)';
      topOk = true;
    } else if (!overheadPark) {
      topOk = true;
      topDetail = 'cam-top rides the polar clamp (no exact-overhead park)';
    } else {
      topDetail = 'cam-top parks the camera exactly overhead — controls.update() will snap it';
    }
  }
}
check('(g) cam-top preset respects the polar clamp', topOk, topDetail);

if (failures > 0) {
  console.log(`FAIL: turntable-orbit contract NOT met (${failures} assertion(s) failed) - camera can spin/tumble`);
  process.exit(1);
}
console.log('PASS: turntable-orbit contract met - rotation orbits, never spins');
