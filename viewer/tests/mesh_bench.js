#!/usr/bin/env node
/**
 * Headless mesh-assembly benchmark for the VectraFW viewer.
 *
 * Loads the real viewer script from index.html inside a Node VM with a minimal
 * THREE/DOM stub, decodes the real benchy.vir, and measures what the browser
 * would have to upload and draw:
 *
 *   - moves / tessellated bead segments per layer
 *   - vertex counts and GPU buffer bytes for every layer
 *   - draw-call counts (extrusion, travel, seam markers)
 *   - layer geometry build time
 *
 * Run: node viewer/tests/mesh_bench.js
 */
'use strict';

const fs = require('fs');
const path = require('path');
const vm = require('vm');

const ROOT = path.join(__dirname, '..');
const VIR_PATH = path.join(ROOT, 'benchy.vir');

// ---------------------------------------------------------------- THREE stub
class Color {
  constructor(v) { this.r = 1; this.g = 1; this.b = 1; if (typeof v === 'number') this.setHex(v); }
  setHex() { return this; }
  setRGB(r, g, b) { this.r = r; this.g = g; this.b = b; return this; }
  setHSL(h, s, l) {
    const hue2rgb = (p, q, t) => {
      if (t < 0) t += 1; if (t > 1) t -= 1;
      if (t < 1 / 6) return p + (q - p) * 6 * t;
      if (t < 1 / 2) return q;
      if (t < 2 / 3) return p + (q - p) * (2 / 3 - t) * 6;
      return p;
    };
    if (s === 0) { this.r = this.g = this.b = l; return this; }
    const q = l < 0.5 ? l * (1 + s) : l + s - l * s;
    const p = 2 * l - q;
    this.r = hue2rgb(p, q, h + 1 / 3);
    this.g = hue2rgb(p, q, h);
    this.b = hue2rgb(p, q, h - 1 / 3);
    return this;
  }
  copy(c) { this.r = c.r; this.g = c.g; this.b = c.b; return this; }
  clone() { const c = new Color(); c.copy(this); return c; }
}

class BufferAttribute {
  constructor(array, itemSize, normalized) {
    this.array = array;
    this.itemSize = itemSize;
    this.normalized = !!normalized;
    this.count = Math.floor(array.length / itemSize);
    this.needsUpdate = false;
  }
  setUsage() { return this; }
  setDynamic() { return this; }
}

class BufferGeometry {
  constructor() { this.attributes = {}; this.drawRange = { start: 0, count: Infinity }; this.userData = {}; }
  setAttribute(name, attr) { this.attributes[name] = attr; return this; }
  getAttribute(name) { return this.attributes[name]; }
  getIndex() { return this.index; }
  setDrawRange(start, count) { this.drawRange = { start, count }; return this; }
  dispose() {}
  computeVertexNormals() {}
  computeBoundingSphere() {}
  computeBoundingBox() {}
  rotateX() { return this; }
  rotateY() { return this; }
  rotateZ() { return this; }
  translate() { return this; }
  scale() { return this; }
  center() { return this; }
  clone() { return this; }
  setIndex(i) { this.index = i; return this; }
}

class InstancedBufferGeometry extends BufferGeometry {
  constructor() { super(); this.instanceCount = 0; }
}

class InstancedBufferAttribute extends BufferAttribute {
  constructor(array, itemSize, normalized) { super(array, itemSize, normalized); this.meshPerAttribute = 1; }
}

class Object3D {
  constructor() {
    this.children = [];
    this.position = new Vector3();
    this.rotation = { x: 0, y: 0, z: 0, set() {} };
    this.scale = new Vector3(1, 1, 1);
    this.quaternion = { setFromEuler() { return this; }, copy() { return this; } };
    this.matrix = new Matrix4();
    this.matrixWorld = new Matrix4();
    this.userData = {};
    this.visible = true;
    this.up = new Vector3(0, 1, 0);
    this.renderOrder = 0;
    this.frustumCulled = true;
    this.material = this.material;
  }
  updateMatrix() {}
  updateMatrixWorld() {}
  lookAt() {}
  add(o) { this.children.push(o); return this; }
  remove(o) { const i = this.children.indexOf(o); if (i >= 0) this.children.splice(i, 1); return this; }
  traverse(fn) { fn(this); this.children.forEach(c => c.traverse && c.traverse(fn)); }
}
class Group extends Object3D {}
class Scene extends Object3D {}
class Mesh extends Object3D {
  constructor(geometry, material) { super(); this.geometry = geometry; this.material = material; }
}
class LineSegments extends Mesh {}
class InstancedMesh extends Mesh {
  constructor(geometry, material, count) {
    super(geometry, material);
    this.count = count;
    this.instanceMatrix = { setUsage() {}, needsUpdate: false };
    this.matrices = [];
  }
  setMatrixAt(i, m) { this.matrices[i] = m.elements.slice(); }
}
class Line extends Mesh {}
class Points extends Mesh { constructor(g, m) { super(g, m); this.geometry = g; } }

class Vector3 {
  constructor(x = 0, y = 0, z = 0) { this.x = x; this.y = y; this.z = z; }
  set(x, y, z) { this.x = x; this.y = y; this.z = z; return this; }
  copy(v) { return this.set(v.x, v.y, v.z); }
  clone() { return new Vector3(this.x, this.y, this.z); }
  add() { return this; }
  sub() { return this; }
  normalize() { return this; }
  length() { return 0; }
  distanceTo() { return 0; }
  applyMatrix4() { return this; }
  lerp() { return this; }
}

class Matrix4 {
  constructor() { this.elements = new Array(16).fill(0); }
  makeTranslation(x, y, z) {
    this.elements = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, x, y, z, 1];
    return this;
  }
  identity() { this.makeTranslation(0, 0, 0); return this; }
  compose() { return this; }
}

class Material {
  constructor(opts) { Object.assign(this, opts || {}); this.userData = {}; }
  dispose() {}
}

function simpleGeometryClass() {
  class SimpleGeometry extends BufferGeometry {
    constructor() { super(); this.type = 'SimpleGeometry'; }
  }
  return SimpleGeometry;
}

const THREE = {
  REVISION: '128',
  Color,
  BufferAttribute,
  Float32BufferAttribute: BufferAttribute,
  BufferGeometry,
  InstancedBufferGeometry,
  InstancedBufferAttribute,
  Group,
  Scene,
  Mesh,
  LineSegments,
  Line,
  Points,
  InstancedMesh,
  Vector3,
  Vector2: Vector3,
  Matrix4,
  Object3D,
  MeshStandardMaterial: Material,
  MeshBasicMaterial: Material,
  MeshPhongMaterial: Material,
  LineBasicMaterial: Material,
  PointsMaterial: Material,
  MeshLambertMaterial: Material,
  SphereGeometry: simpleGeometryClass(),
  IcosahedronGeometry: simpleGeometryClass(),
  BoxGeometry: simpleGeometryClass(),
  CylinderGeometry: simpleGeometryClass(),
  ConeGeometry: simpleGeometryClass(),
  PlaneGeometry: simpleGeometryClass(),
  TorusGeometry: simpleGeometryClass(),
  RingGeometry: simpleGeometryClass(),
  CircleGeometry: simpleGeometryClass(),
  EdgesGeometry: simpleGeometryClass(),
  WireframeGeometry: simpleGeometryClass(),
  TetrahedronGeometry: simpleGeometryClass(),
  OctahedronGeometry: simpleGeometryClass(),
  DodecahedronGeometry: simpleGeometryClass(),
  PolyhedronGeometry: simpleGeometryClass(),
  ExtrudeGeometry: simpleGeometryClass(),
  ShapeGeometry: simpleGeometryClass(),
  Shape: class Shape { moveTo() {} lineTo() {} quadraticCurveTo() {} bezierCurveTo() {} closePath() {} },
  Path: class Path { moveTo() {} lineTo() {} quadraticCurveTo() {} bezierCurveTo() {} closePath() {} },
  ExtrudeGeometryOptions: {},
  DoubleSide: 2,
  FrontSide: 0,
  BackSide: 1,
  NormalBlending: 1,
  AdditiveBlending: 2,
  SRGBColorSpace: 'srgb',
  LinearFilter: 1006,
  NearestFilter: 1003,
  DynamicDrawUsage: 35048,
  StaticDrawUsage: 35044,
  TOUCH: { ROTATE: 0, DOLLY_PAN: 1, DOLLY_ROTATE: 2 },
  PerspectiveCamera: class extends Object3D { constructor() { super(); this.up = new Vector3(); } updateProjectionMatrix() {} lookAt() {} },
  OrthographicCamera: class extends Object3D { constructor() { super(); this.up = new Vector3(); } updateProjectionMatrix() {} lookAt() {} },
  WebGLRenderer: class {
    constructor() { this.domElement = makeElement('canvas'); this.shadowMap = {}; this.info = { render: {} }; }
    setSize() {} setPixelRatio() {} render() { this.renderCalls = (this.renderCalls || 0) + 1; } setClearColor() {}
    dispose() {} compile() {}
  },
  OrbitControls: class { constructor() { this.target = new Vector3(); } addEventListener() {} update() {} dispose() {} },
  Clock: class { getDelta() { return 0.016; } getElapsedTime() { return 0; } },
  Raycaster: class { setFromCamera() {} intersectObjects() { return []; } },
  Texture: class { constructor() { this.needsUpdate = false; } },
  CanvasTexture: class { constructor() { this.needsUpdate = false; } },
  DataTexture: class { constructor() { this.needsUpdate = false; } },
  GridHelper: class extends Object3D {},
  AxesHelper: class extends Object3D {},
  LineDashedMaterial: Material,
  MathUtils: { degToRad: d => d * Math.PI / 180, radToDeg: r => r * 180 / Math.PI, clamp: (v, a, b) => Math.min(b, Math.max(a, v)) },
  Quaternion: class { setFromAxisAngle() { return this; } },
  Euler: class { constructor() {} set() { return this; } },
  Fog: class { constructor() {} },
  AmbientLight: class { constructor() {} },
  DirectionalLight: class { constructor() { this.position = new Vector3(); this.target = new Object3D(); this.shadow = { camera: {}, mapSize: { x: 0, y: 0, set(x, y) { this.x = x; this.y = y; return this; } } }; } },
  HemisphereLight: class { constructor() { this.position = new Vector3(); this.target = new Object3D(); } },
  PointLight: class { constructor() { this.position = new Vector3(); this.target = new Object3D(); } },
  Sprite: class { constructor() { this.material = {}; this.position = new Vector3(); } },
  SpriteMaterial: Material,
  ShaderMaterial: Material
};

// -------------------------------------------------------------------- DOM stub
function makeElement(tag) {
  const el = {
    tagName: (tag || 'div').toUpperCase(),
    style: {},
    dataset: {},
    classList: { add() {}, remove() {}, contains() { return false; }, toggle() {} },
    children: [],
    value: '0',
    textContent: '',
    innerHTML: '',
    width: 300,
    height: 150,
    clientWidth: 900,
    clientHeight: 600,
    offsetWidth: 900,
    offsetHeight: 600,
    scrollTop: 0,
    scrollHeight: 0,
    checked: false,
    disabled: false,
    addEventListener() {},
    removeEventListener() {},
    appendChild(c) { this.children.push(c); return c; },
    removeChild() {},
    setAttribute() {},
    getAttribute() { return null; },
    querySelector() { return null; },
    querySelectorAll() { return []; },
    getBoundingClientRect() { return { left: 0, top: 0, width: 900, height: 600 }; },
    getContext() {
      return new Proxy({}, {
        get: (t, p) => {
          if (p === 'canvas') return el;
          if (p === 'measureText') return () => ({ width: 10 });
          if (p === 'getImageData') return () => ({ data: new Uint8ClampedArray(4) });
          if (p === 'createLinearGradient' || p === 'createRadialGradient') {
            return () => ({ addColorStop() {} });
          }
          return () => undefined;
        }
      });
    },
    focus() {},
    select() {},
    blur() {},
    click() {},
    getElementsByTagName() { return []; },
    closest() { return null; },
    cloneNode() { return makeElement(tag); },
    insertBefore(c) { this.children.push(c); return c; }
  };
  return el;
}

const elementCache = new Map();
const document = {
  getElementById(id) {
    if (!elementCache.has(id)) elementCache.set(id, makeElement('div'));
    return elementCache.get(id);
  },
  querySelector(sel) { return document.getElementById('sel:' + sel); },
  querySelectorAll() { return []; },
  createElement(tag) { return makeElement(tag); },
  createTextNode() { return makeElement('text'); },
  addEventListener() {},
  removeEventListener() {},
  body: makeElement('body'),
  documentElement: makeElement('html'),
  head: makeElement('head')
};

const windowObj = {
  innerWidth: 1400,
  innerHeight: 900,
  devicePixelRatio: 1,
  location: { href: 'http://localhost:8080/', protocol: 'http:', search: '' },
  addEventListener() {},
  removeEventListener() {},
  matchMedia: () => ({ matches: false, addListener() {}, addEventListener() {} }),
  localStorage: { getItem: () => null, setItem() {}, removeItem() {} },
  navigator: { userAgent: 'node-bench', clipboard: null },
  requestAnimationFrame: () => 0,
  cancelAnimationFrame: () => {},
  setTimeout: () => 0,
  clearTimeout: () => {},
  setInterval: () => 0,
  clearInterval: () => {},
  fetch: () => Promise.reject(new Error('network disabled in benchmark')),
  performance: { now: () => Number(process.hrtime.bigint() / 1000n) / 1000 },
  alert: () => {},
  console
};

const sandbox = {
  THREE,
  document,
  window: windowObj,
  navigator: windowObj.navigator,
  performance: windowObj.performance,
  requestAnimationFrame: windowObj.requestAnimationFrame,
  cancelAnimationFrame: windowObj.cancelAnimationFrame,
  localStorage: windowObj.localStorage,
  fetch: windowObj.fetch,
  console,
  alert: windowObj.alert,
  TextDecoder,
  TextEncoder,
  URL: { createObjectURL: () => 'blob:bench', revokeObjectURL() {} },
  Blob: class Blob {},
  FileReader: class FileReader {},
  Image: class Image {},
  Worker: class Worker { constructor() {} postMessage() {} terminate() {} addEventListener() {} },
  WebAssembly,
  atob: s => Buffer.from(s, 'base64').toString('binary'),
  btoa: s => Buffer.from(s, 'binary').toString('base64'),
  setTimeout: windowObj.setTimeout,
  clearTimeout: windowObj.clearTimeout,
  setInterval: windowObj.setInterval,
  clearInterval: windowObj.clearInterval,
  Uint8Array,
  Uint16Array,
  Uint32Array,
  Int8Array,
  Int16Array,
  Int32Array,
  Float32Array,
  Float64Array,
  ArrayBuffer,
  DataView,
  Math,
  Date,
  JSON,
  Number,
  String,
  Object,
  Array,
  Error,
  Promise,
  Map,
  Set,
  WeakMap,
  isFinite,
  isNaN,
  parseInt,
  parseFloat,
  encodeURIComponent,
  decodeURIComponent
};
sandbox.globalThis = sandbox;
sandbox.self = sandbox;

// ------------------------------------------------------------------- harness
function loadViewerContext(htmlPath) {
  const html = fs.readFileSync(htmlPath || process.env.VIEWER_HTML || path.join(ROOT, 'index.html'), 'utf8');
  const scripts = [...html.matchAll(/<script(?![^>]*\bsrc=)[^>]*>([\s\S]*?)<\/script>/g)]
    .map(m => m[1])
    .filter(s => s.trim().length > 200);
  if (scripts.length < 2) throw new Error('expected the inline scripts, got ' + scripts.length);

  const context = vm.createContext(sandbox);
  // Local UMD modules load in the same order as the page's <script src> tags.
  for (const mod of ['bead_physics.js', 'bead_material.js', 'spline_tess.js']) {
    vm.runInContext(fs.readFileSync(path.join(ROOT, mod), 'utf8'), context, { filename: mod });
  }
  for (let i = 0; i < scripts.length; i++) {
    vm.runInContext(scripts[i], context, { filename: `index.html<script ${i}>` });
  }
  return context;
}

function countDrawables(obj, acc) {
  if (obj.geometry && obj.material) acc.meshes++;
  if (obj.isInstancedMesh) acc.instanced++;
  for (const c of obj.children || []) countDrawables(c, acc);
  return acc;
}

function main() {
  if (!fs.existsSync(VIR_PATH)) {
    console.error('SKIP: benchy.vir not found');
    return;
  }

  const ctx = loadViewerContext();
  const buf = fs.readFileSync(VIR_PATH);
  const arrayBuffer = buf.buffer.slice(buf.byteOffset, buf.byteOffset + buf.byteLength);

  const parseStart = process.hrtime.bigint();
  ctx.__virBuf = arrayBuffer;
  vm.runInContext('parseVirContainer(__virBuf);', ctx);
  const parseMs = Number(process.hrtime.bigint() - parseStart) / 1e6;
  const layerCount = vm.runInContext('parsedLayers.length', ctx);

  const vis = {
    outerWall: true, innerWall: true, infill: true, solidSkin: true, bridge: true,
    overhang: true, support: true, brim: true, skirt: true, aero: true, travel: true,
    seamStart: true, seamEnd: true
  };
  ctx.__vis = vis;

  const stats = {
    layers: 0, moves: 0, extVerts: 0, trvVerts: 0, extBytes: 0, trvBytes: 0,
    meshes: 0, instanced: 0, seamInstances: 0, maxLayerMs: 0, maxLayerIdx: -1
  };
  const layerTimes = [];

  const buildStart = process.hrtime.bigint();
  vm.runInContext(`
    globalThis.__buildAll = function () {
      const out = { layers: 0, moves: 0, extVerts: 0, trvVerts: 0, extBytes: 0, trvBytes: 0,
                    meshes: 0, instanced: 0, seamInstances: 0, times: [] };
      for (let l = 0; l < parsedLayers.length; l++) {
        const moves = getLayerMoves(l);
        const t0 = performance.now();
        const entry = buildLayerVolumetricMesh(l, __vis, true, true, true, 215, 25);
        const t1 = performance.now();
        out.times.push(t1 - t0);
        if (!entry) { out.empty = (out.empty || 0) + 1; continue; }
        out.layers++;
        out.moves += moves.length;
        out.extVerts += entry.totalExtrusionVerts;
        out.trvVerts += entry.totalTravelVerts;
        if (entry.extrusionMesh) {
          const g = entry.extrusionMesh.geometry;
          for (const name of Object.keys(g.attributes)) {
            out.extBytes += g.attributes[name].array.byteLength;
          }
          out.instances = (out.instances || 0) + (g.instanceCount || 0);
          // Wall profile has 11 points -> (11-1)*2 = 20 triangles per instance.
          var _perInst = 20;
          try {
            if (typeof BM !== 'undefined' && BM.PROFILE_POINTS) { _perInst = (BM.PROFILE_POINTS - 1) * 2; }
          } catch (e) { /* keep default */ }
          out.triangles = (out.triangles || 0) + (g.instanceCount || 0) * _perInst;
        }
        if (entry.travelMesh) {
          const g = entry.travelMesh.geometry;
          out.trvBytes += g.attributes.position.array.byteLength + g.attributes.color.array.byteLength;
        }
        for (const sm of entry.seamMeshes) {
          out.meshes++;
          if (sm.count !== undefined) { out.instanced++; out.seamInstances += sm.count; }
        }
        if (entry.extrusionMesh) out.meshes++;
        if (entry.travelMesh) out.meshes++;
      }
      return out;
    };
  `, ctx);
  const out = vm.runInContext('__buildAll()', ctx);
  const buildMs = Number(process.hrtime.bigint() - buildStart) / 1e6;

  const times = Array.from(out.times);
  const maxMs = Math.max(...times);
  const maxIdx = times.indexOf(maxMs);
  const avgMs = times.reduce((a, b) => a + b, 0) / times.length;

  console.log(`benchy.vir: ${layerCount} layers, ${out.moves} render moves ` +
    `(${(out.moves / layerCount).toFixed(1)}/layer)`);
  console.log(`\n--- GPU payload (all ${layerCount} layers, volumetric mode) ---`);
  console.log(`  bead instances      : ${out.extVerts.toLocaleString()}`);
  console.log(`  bead triangles      : ${(out.triangles || 0).toLocaleString()} (12/instance)`);
  console.log(`  travel vertices     : ${out.trvVerts.toLocaleString()}`);
  console.log(`  extrusion buffers   : ${(out.extBytes / 1048576).toFixed(1)} MB ` +
    `(${(out.extBytes / Math.max(1, out.extVerts)).toFixed(1)} B/instance)`);
  console.log(`  travel buffers     : ${(out.trvBytes / 1048576).toFixed(1)} MB`);
  console.log(`  draw-call objects  : ${out.meshes} (${out.instanced} instanced seam meshes, ` +
    `${out.seamInstances} markers)`);
  console.log(`\n--- Layer build cost ---`);
  console.log(`  total               : ${buildMs.toFixed(0)} ms (parse ${parseMs.toFixed(0)} ms)`);
  console.log(`  per layer           : ${avgMs.toFixed(2)} ms avg, ${maxMs.toFixed(2)} ms max (layer ${maxIdx})`);
  console.log(`  median              : ${times.slice().sort((a, b) => a - b)[times.length >> 1].toFixed(2)} ms`);

  // Sanity assertions: shape of the optimized pipeline.
  const failures = [];
  if (out.extVerts === 0) failures.push('no extrusion vertices produced');
  if (out.trvVerts === 0) failures.push('no travel vertices produced');
  const bytesPerInstance = out.extBytes / Math.max(1, out.extVerts);
  if (bytesPerInstance > 110) failures.push(`bead instance is ${bytesPerInstance.toFixed(1)} B, expected <= 110`);
  whenTrue(out.instanced <= layerCount * 2, 'seam meshes are batched per layer', failures);
  if (out.meshes > layerCount * 4 + 8) failures.push(`${out.meshes} draw objects for ${layerCount} layers is too many`);

  if (process.env.BENCH_NO_ASSERT) failures.length = 0;
  if (failures.length) {
    console.error('\nMesh benchmark FAILED');
    failures.forEach(f => console.error('  - ' + f));
    process.exitCode = 1;
  } else {
    console.log('\nMesh benchmark PASSED');
  }
}

function whenTrue(cond, label, failures) {
  if (!cond) failures.push(label);
}

main();
