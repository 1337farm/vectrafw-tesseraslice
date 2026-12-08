'use strict';
// CLAIM-1111: maximized 3D view (vp-full) must return to split screen.
// Functional round-trip test (no browser needed): loads the REAL
// viewer_native.js (native path) and the REAL main.js (legacy/WebGL fallback
// path) into a layout-emulating fake DOM, clicks Full -> Normal -> Escape,
// and asserts the container class, body scroll lock, tab state, layout box
// AND renderer surface all come back to split.
//
// Background: the native path already converges the surface by polling until
// the box is stable plus a guaranteed late sync (CLAIM-1005/1009/1013/1019).
// The legacy path only re-synced on rAF + a 150ms timeout, both of which land
// mid-transition; when the final ResizeObserver delivery was dropped
// (RO-loop skip) nothing re-synced after the box settled, so the renderer
// (and its fullscreen-px canvas style) stayed big while the tabs showed
// split: "maximized will not go back to split screen".
//
// Run: node viewer/tests/viewport_return_test.js   (exit 0 = pass)
const vm = require('vm');
const fs = require('fs');
const path = require('path');

const ROOT = path.join(__dirname, '..');
const SPLIT = { w: 390, h: 422 };   // phone-portrait split box
const FULL = { w: 390, h: 844 };    // vp-full overlay box
const MINH = 48;

let failures = 0;
// node <16 has no global `performance`, but the vm context below captures
// this binding at creation (pre-existing red on HEAD: ReferenceError at
// context setup, before any check ran — same failure with a clean tree).
let performance;
try { performance = require('perf_hooks').performance; }
catch (_) { performance = { now: () => Date.now() }; }
function check(name, cond, extra) {
  if (cond) console.log('ok   - ' + name);
  else { console.error('FAIL - ' + name + (extra ? ' :: ' + extra : '')); failures++; }
}
function sleep(ms) { return new Promise((r) => setTimeout(r, ms)); }

// ---------- minimal fake DOM with layout derived from viewport classes ----------
function makeClassList() {
  const s = new Set();
  return {
    add(...c) { c.forEach((x) => s.add(x)); },
    remove(...c) { c.forEach((x) => s.delete(x)); },
    toggle(c, f) {
      if (f === undefined) { if (s.has(c)) s.delete(c); else s.add(c); }
      else if (f) s.add(c); else s.delete(c);
      return s.has(c);
    },
    contains(c) { return s.has(c); },
    toString() { return [...s].join(' '); },
  };
}

class FakeEl {
  constructor(id) {
    this.id = id || '';
    this.classList = makeClassList();
    this.style = {};
    this.dataset = {};
    this.children = [];
    this.listeners = {};
    this.value = '0'; this.max = '100'; this.min = '0';
    this.textContent = ''; this.innerHTML = '';
    this.disabled = false; this.checked = false;
    this.width = 300; this.height = 150; // canvas backing store
  }
  addEventListener(t, fn) { (this.listeners[t] = this.listeners[t] || []).push(fn); }
  removeEventListener() {}
  click() { (this.listeners.click || []).forEach((fn) => fn({ target: this })); }
  dispatch(t, ev) { (this.listeners[t] || []).forEach((fn) => fn(ev || { target: this })); }
  appendChild(c) { this.children.push(c); return c; }
  removeChild(c) { this.children = this.children.filter((x) => x !== c); return c; }
  querySelector() { return null; }
  querySelectorAll() { return []; }
  contains() { return false; }
  closest() { return null; }
  getBoundingClientRect() {
    return { x: 0, y: 0, left: 0, top: 0, width: this.clientWidth || 0, height: this.clientHeight || 0 };
  }
  setAttribute() {}
  getAttribute() { return null; }
  getContext() { return absorb(); }
  select() {}
  focus() {}
}

// Absorbing stub: any property get/call/construct succeeds. 'then' is
// undefined so awaited stubs never hang; primitives coerce sanely.
function absorb() {
  const fn = function () { return proxy; };
  const proxy = new Proxy(fn, {
    get(t, p) {
      if (p === 'then') return undefined;
      if (p === Symbol.toPrimitive) return () => 0;
      if (p === 'valueOf') return () => 0;
      if (p === 'toString') return () => '[stub]';
      return proxy;
    },
    set() { return true; },
    apply() { return proxy; },
    construct() { return proxy; },
  });
  return proxy;
}

function makeHarness(opts) {
  opts = opts || {};
  const byId = new Map();
  const docListeners = {};
  const winListeners = {};
  const rafQueue = [];
  let roCb = null;

  // Special layout-driven container: box follows the mode classes.
  const container = new FakeEl('viewport-container');
  Object.defineProperty(container, 'clientWidth', { get() { return SPLIT.w; } });
  Object.defineProperty(container, 'clientHeight', {
    get() {
      if (this.classList.contains('vp-full')) return FULL.h;
      if (this.classList.contains('vp-min')) return MINH;
      if (this._anim) {
        const t = (Date.now() - this._anim.t0) / this._anim.dur;
        if (t >= 1) { this._anim = null; return SPLIT.h; }
        const e = t < 0.5 ? 2 * t * t : 1 - Math.pow(-2 * t + 2, 2) / 2;
        return Math.round(this._anim.fromH + (SPLIT.h - this._anim.fromH) * e);
      }
      return SPLIT.h;
    },
  });
  Object.defineProperty(container, 'offsetWidth', { get() { return this.clientWidth; } });
  Object.defineProperty(container, 'offsetHeight', { get() { return this.clientHeight; } });
  byId.set('viewport-container', container);

  const canvas = new FakeEl('webgl-canvas');
  byId.set('webgl-canvas', canvas);

  const body = new FakeEl('body');
  const head = new FakeEl('head');

  const document = {
    getElementById(id) {
      if (!byId.has(id)) byId.set(id, new FakeEl(id));
      return byId.get(id);
    },
    createElement(tag) { return new FakeEl(tag); },
    addEventListener(t, fn) { (docListeners[t] = docListeners[t] || []).push(fn); },
    removeEventListener() {},
    body, head,
    documentElement: new FakeEl('html'),
    hidden: false,
    querySelector() { return null; },
    querySelectorAll() { return []; },
    execCommand() { return false; },
  };
  const window = {
    addEventListener(t, fn) { (winListeners[t] = winListeners[t] || []).push(fn); },
    removeEventListener() {},
    requestAnimationFrame(cb) { rafQueue.push(cb); return rafQueue.length; },
    innerWidth: SPLIT.w, innerHeight: FULL.h, devicePixelRatio: 1,
    location: { href: 'http://127.0.0.1:8923/viewer/', search: '', origin: 'http://127.0.0.1:8923' },
  };
  const navigator = { userAgent: 'viewport-return-test' };
  if (opts.gpu) navigator.gpu = {};
  if (opts.resizeObserver) {
    window.ResizeObserver = function (cb) {
      roCb = cb;
      return { observe() {}, unobserve() {}, disconnect() {} };
    };
  }

  function fireDoc(t, ev) { (docListeners[t] || []).forEach((fn) => fn(ev)); }
  function fireWin(t, ev) { (winListeners[t] || []).forEach((fn) => fn(ev)); }
  function flushRAF() {
    const q = rafQueue.splice(0);
    q.forEach((cb) => { try { cb(performance.now()); } catch (_) {} });
  }
  function fireRO() { if (roCb) { try { roCb(); } catch (_) {} } }

  return { byId, document, window, navigator, container, canvas, body, fireDoc, fireWin, flushRAF, fireRO, rafQueue };
}

function boxOf(container) {
  return { w: container.clientWidth, h: container.clientHeight };
}

// ---------- Part A: native path (viewer_native.js) ----------
async function partNative() {
  console.log('-- native path (viewer_native.js): Full -> Normal -> Escape --');
  const H = makeHarness({ gpu: true });
  const src = fs.readFileSync(path.join(ROOT, 'viewer_native.js'), 'utf8');
  const ctx = vm.createContext({
    window: H.window, document: H.document, navigator: H.navigator,
    setTimeout, clearTimeout, performance, URLSearchParams,
    fetch: () => Promise.resolve({ ok: false, json: () => Promise.resolve(null) }),
    console, Math, JSON, Date, Object, Array,
  });
  ctx.window.window = ctx.window;
  vm.runInContext(src, ctx, { filename: 'viewer_native.js' });
  H.fireDoc('DOMContentLoaded', {});
  await sleep(50); // let the (rejected) wasm import settle into the hybrid stub

  const click = (id) => H.document.getElementById(id).click();
  const cls = () => H.container.className !== undefined ? H.container.classList.toString() : '';
  void cls;

  const s0 = boxOf(H.container);
  check('native starts in split layout', s0.w === SPLIT.w && s0.h === SPLIT.h, JSON.stringify(s0));

  click('btn-vp-full');
  H.flushRAF();
  await sleep(400);
  check('native Full adds vp-full', H.container.classList.contains('vp-full'));
  check('native Full locks body scroll', H.document.body.classList.contains('vp-full-open'));
  check('native Full marks Full tab active', H.document.getElementById('btn-vp-full').classList.contains('active'));
  const s1 = boxOf(H.container);
  check('native Full box is fullscreen', s1.w === FULL.w && s1.h === FULL.h, JSON.stringify(s1));

  click('btn-vp-normal');
  H.flushRAF();
  await sleep(1600); // past converge polls + guaranteed 1200ms late sync
  check('native Normal removes vp-full', !H.container.classList.contains('vp-full'));
  check('native Normal releases body scroll lock', !H.document.body.classList.contains('vp-full-open'));
  check('native Normal marks Normal tab active',
    H.document.getElementById('btn-vp-normal').classList.contains('active') &&
    !H.document.getElementById('btn-vp-full').classList.contains('active'));
  const s2 = boxOf(H.container);
  check('native Normal restores split box', s2.w === SPLIT.w && s2.h === SPLIT.h, JSON.stringify(s2));

  click('btn-vp-full');
  H.flushRAF();
  await sleep(400);
  check('native re-Full re-enters overlay', H.container.classList.contains('vp-full'));
  H.fireDoc('keydown', { key: 'Escape' });
  H.flushRAF();
  await sleep(400);
  check('native Escape removes vp-full', !H.container.classList.contains('vp-full'));
  const s3 = boxOf(H.container);
  check('native Escape restores split box', s3.w === SPLIT.w && s3.h === SPLIT.h, JSON.stringify(s3));

  // CLAIM-1112: Min -> Normal (second portrait-only wedge from the phone).
  click('btn-vp-min');
  H.flushRAF();
  await sleep(400);
  check('native Min adds vp-min', H.container.classList.contains('vp-min'));
  const sm = boxOf(H.container);
  check('native Min box is the compact bar', sm.w === SPLIT.w && sm.h === MINH, JSON.stringify(sm));
  click('btn-vp-normal');
  H.flushRAF(); H.flushRAF(); // nested rAF restores the author transition
  await sleep(1600); // past converge polls + 600ms verify + 1200ms late sync
  check('native Normal removes vp-min', !H.container.classList.contains('vp-min'));
  check('native Min->Normal restores the author transition (no stuck inline none)',
    H.container.style.transition === '' || H.container.style.transition === undefined,
    JSON.stringify(H.container.style.transition));
  const sm2 = boxOf(H.container);
  check('native Min->Normal restores split box', sm2.w === SPLIT.w && sm2.h === SPLIT.h, JSON.stringify(sm2));
}

// ---------- Part B: legacy path (main.js, WebGL fallback on LAN/phones) ----------
async function partLegacy() {
  console.log('-- legacy path (main.js): Full -> Normal with dropped final RO --');
  const H = makeHarness({ resizeObserver: true });

  // Behavioral THREE stub: real Vector2 + WebGLRenderer size contract
  // (THREE's setSize(w,h) also stamps canvas.style px — the stale-size vector).
  const sizes = [];
  function RealVector2() { this.x = 0; this.y = 0; }
  RealVector2.prototype.set = function (x, y) { this.x = x; this.y = y; };
  function RealRenderer(opts) {
    this._w = 0; this._h = 0;
    this.domElement = (opts && opts.canvas) || H.canvas;
    this.setPixelRatio = function () {};
    this.getSize = function (v) { v.set(this._w, this._h); return v; };
    this.setSize = function (w, h, updateStyle) {
      this._w = Math.round(w); this._h = Math.round(h);
      sizes.push([this._w, this._h]);
      H.canvas.width = this._w; H.canvas.height = this._h;
      if (updateStyle !== false) {
        H.canvas.style.width = this._w + 'px';
        H.canvas.style.height = this._h + 'px';
      }
    };
    this.render = function () {};
  }
  const THREE = new Proxy({ Vector2: RealVector2, WebGLRenderer: RealRenderer }, {
    get(t, p) {
      if (p in t) return t[p];
      const a = absorb();
      t[p] = a;
      return a;
    },
    set(t, p, v) { t[p] = v; return true; },
  });
  const Telemetry = { log() {}, reportToServer() {} };

  const src = fs.readFileSync(path.join(ROOT, 'main.js'), 'utf8');
  const ctx = vm.createContext({
    window: H.window, document: H.document, navigator: H.navigator,
    setTimeout, clearTimeout, performance, URLSearchParams,
    requestAnimationFrame: (cb) => H.window.requestAnimationFrame(cb),
    cancelAnimationFrame: () => {},
    ResizeObserver: H.window.ResizeObserver,
    THREE, Telemetry, console, Math, JSON, Date, Object, Array, isFinite,
  });
  ctx.window.window = ctx.window;
  H.window.__hybridDriver = true; // DCL autoload yields; top-level wiring runs
  vm.runInContext(src, ctx, { filename: 'main.js' });
  H.fireWin('DOMContentLoaded', {});
  H.flushRAF(); H.fireRO();
  await sleep(50);
  const rendererSize = () => sizes.length ? sizes[sizes.length - 1] : null;

  const click = (id) => H.document.getElementById(id).click();

  check('legacy boots at split surface size',
    !!rendererSize() && rendererSize()[0] === SPLIT.w && rendererSize()[1] === SPLIT.h,
    JSON.stringify(rendererSize()));

  click('btn-vp-full');
  H.flushRAF(); H.fireRO();
  await sleep(300);
  check('legacy Full adds vp-full', H.container.classList.contains('vp-full'));
  check('legacy Full locks body scroll', H.document.body.classList.contains('vp-full-open'));
  const sf = rendererSize();
  check('legacy Full surface follows overlay',
    !!sf && sf[0] === FULL.w && sf[1] === FULL.h, JSON.stringify(sf));

  // Return trip under real-phone conditions: the box animates 844 -> 422
  // over ~250ms; the rAF + 150ms syncs both sample mid-transition and the
  // final ResizeObserver delivery is dropped (RO-loop skip). A correct
  // driver converges after the box settles (poll + late sync).
  click('btn-vp-normal');
  H.container._anim = { fromH: FULL.h, t0: Date.now(), dur: 250 };
  H.flushRAF(); // ~16ms: mid-transition read
  await sleep(60); H.fireRO();   // intermediate delivery only
  await sleep(60); H.fireRO();   // intermediate delivery only
  await sleep(120);              // 150ms legacy timeout lands mid-transition
  // (final RO after settle is DROPPED here)
  await sleep(1400);             // past settle + any guaranteed late sync
  // NOTE: no RO/rAF delivery after the drop on purpose — a dropped final
  // RO is exactly the field condition. Any post-settle delivery would heal
  // even the unfixed driver and mask the wedge.

  check('legacy Normal removes vp-full', !H.container.classList.contains('vp-full'));
  const sn = rendererSize();
  check('legacy Normal surface returns to split size (not stranded mid-transition)',
    !!sn && sn[0] === SPLIT.w && sn[1] === SPLIT.h, JSON.stringify(sn));
  check('legacy Normal canvas style returns to split px',
    H.canvas.style.width === SPLIT.w + 'px' && H.canvas.style.height === SPLIT.h + 'px',
    JSON.stringify(H.canvas.style));
  check('legacy Normal releases body scroll lock', !H.document.body.classList.contains('vp-full-open'));
  check('legacy Normal marks Normal tab active',
    H.document.getElementById('btn-vp-normal').classList.contains('active'));

  // Escape path from a fresh maximize (instant box, RO delivered).
  H.container._anim = null;
  click('btn-vp-full');
  H.flushRAF(); H.fireRO();
  await sleep(300);
  check('legacy re-Full re-enters overlay', H.container.classList.contains('vp-full'));
  H.fireWin('keydown', { key: 'Escape' });
  H.flushRAF(); H.fireRO();
  await sleep(1400);
  H.flushRAF(); H.fireRO();
  await sleep(100);
  check('legacy Escape removes vp-full', !H.container.classList.contains('vp-full'));
  const se = rendererSize();
  check('legacy Escape surface returns to split size',
    !!se && se[0] === SPLIT.w && se[1] === SPLIT.h, JSON.stringify(se));
}

(async () => {
  await partNative();
  await partLegacy();
  if (failures) { console.error(`RESULT: FAIL (${failures} failing checks)`); process.exit(1); }
  console.log('PASS: maximized 3D view returns to split screen on both drivers (CLAIM-1111)');
})();
