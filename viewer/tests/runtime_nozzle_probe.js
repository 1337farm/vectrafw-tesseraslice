// Runtime probe: nozzle-vs-filament correspondence on the CURRENT build.
// Loads the real viewer/main.js functions (extracted, unmodified) with a
// THREE/DOM stub, feeds a real benchy .vir layer, builds the volumetric
// mesh, then asserts per-frame: the nozzle tip == the last DRAWN vertex.
//
// Usage: node viewer/tests/runtime_nozzle_probe.js [layer] [intra]
//   exit 0 = nozzle tracks drawn filament; exit 1 = desync with numbers.
// This is a diagnostic probe (not a pinned contract): it runs the actual
// code path and reports measurements.
'use strict';
const fs = require('fs');
const path = require('path');

const layerArg = parseInt(process.argv[2] || '3', 10);
const intraArg = parseFloat(process.argv[3] || '0.5');

// ---- minimal THREE stub (records geometry, no GL) ----
class Float32Attr { constructor(a, n) { this.array = a; this.itemSize = n; this.count = a.length / n; } }
class FakeGeom {
  constructor() { this.attrs = {}; this.drawRange = { start: 0, count: Infinity }; }
  setAttribute(n, a) { this.attrs[n] = a; }
  setDrawRange(s, c) { this.drawRange = { start: s, count: c }; }
}
class FakeMesh {
  constructor(g, m) { this.geometry = g; this.material = m; this.visible = true; this.userData = {}; }
}
class Color {
  constructor() { this.r = 1; this.g = 1; this.b = 1; }
  setHSL() { return this; } setRGB(r, g, b) { this.r = r; this.g = g; this.b = b; return this; }
  getHexString() { return 'ffffff'; }
}
global.THREE = {
  BufferGeometry: FakeGeom,
  Float32BufferAttribute: Float32Attr,
  Mesh: FakeMesh,
  LineSegments: FakeMesh,
  LineBasicMaterial: class { constructor(o) { this.o = o; } },
  MeshStandardMaterial: class { constructor(o) { this.o = o; } },
  Group: class {
    constructor() { this.children = []; this.visible = true; }
    add(o) { this.children.push(o); }
    remove(o) { this.children = this.children.filter((c) => c !== o); }
    traverse(fn) { fn(this); this.children.forEach((c) => c.traverse ? c.traverse(fn) : fn(c)); }
  },
  Color,
  DoubleSide: 2,
};

// ---- minimal document stub (all vis on, volumetric on) ----
const visDefaults = {
  'chk-volumetric': true, 'chk-squish-droop': true, 'chk-wave-stabilizer': false,
  'chk-outer-wall': true, 'chk-inner-wall': true, 'chk-infill': true,
  'chk-solid-skin': true, 'chk-bridge': true, 'chk-overhang': true,
  'chk-support': true, 'chk-travel': true, 'chk-nozzle-indicator': true,
  'input-nozzle-temp': '215', 'input-ambient-temp': '25',
  'sel-overhang-angle': '60', 'layer-slider': '3', 'intralayer-slider': '500',
};
global.document = {
  hidden: false,
  getElementById: (id) => {
    if (id in visDefaults) return { checked: visDefaults[id], value: String(visDefaults[id]) };
    return { checked: true, value: '', textContent: '', style: {}, classList: { toggle() {} },
      setAttribute() {}, addEventListener() {}, appendChild() {} };
  },
};
global.window = global;
global.performance = { now: () => Date.now() };
global.requestAnimationFrame = () => {};
global.cancelAnimationFrame = () => {};
global.Telemetry = { log() {} };

// ---- load extracted functions from the CURRENT main.js ----
const mainSrc = fs.readFileSync(path.join(__dirname, '..', 'main.js'), 'utf8');
function extract(name) {
  const i = mainSrc.indexOf('function ' + name + '(');
  if (i < 0) throw new Error('missing ' + name);
  let j = mainSrc.indexOf('{', i), depth = 0;
  for (let k = j; k < mainSrc.length; k++) {
    if (mainSrc[k] === '{') depth++;
    else if (mainSrc[k] === '}') { depth--; if (depth === 0) return mainSrc.slice(i, k + 1); }
  }
  throw new Error('unbalanced ' + name);
}
// role colors + helpers referenced by the builder
const roleSrc = mainSrc.slice(mainSrc.indexOf('const ROLE_COLORS = {'),
  mainSrc.indexOf('function getPressureColor'));
const needFns = ['parseVirPacketBlock', 'decodeVirPacketBlockPacket', 'getVirPacketView', 'computeLayerDrawState', 'getLayerMoves', 'buildLayerVolumetricMesh',
  'applyLayerProgress', 'updateNozzleFromDrawState', 'updateNozzlePosition',
  'layerBuildOrder', 'getSpeedColor', 'getThermalColor', 'getFanColor',
  'getHealingColor', 'getPressureColor', 'updateOverflowFade',
  'invalidateLayerMeshCache', 'disposeLayerMeshEntry'];
let lib = 'let currentToolpathGroup = null;\nlet cachedLayerMeshes = [];\n' +
  'let renderedTopLayer = -1;\nlet renderedTopVerts = 0;\n' +
  'let parsedLayers = global.__parsedLayers || [];\nlet allMoves = [];\nlet currentRenderMode = \'role\';\n' +
  'let Playback = { isPlaying: false };\nlet scene = null;\nlet nozzleAssembly = null;\n' +
  'let progressiveTimer = null;\nlet cachedVisHash = \'\';\nlet virContainerContext = global.__virCtx || null;\n' +
  'const globalBounds = { cx: 110, cy: 110, cz: 24 };\n' +
  'function requestRender() {}\nfunction updateLayerDisplay() {}\n' +
  'function updateNozzlePosition() {}\nfunction setDrawRangeShim() {}\n' +
  roleSrc + '\n' + needFns.map(extract).join('\n\n');
lib += '\n;module.exports = { buildLayerVolumetricMesh, computeLayerDrawState, getLayerMoves, applyLayerProgress };';
fs.writeFileSync('/tmp/probe_lib.js', lib);


// ---- load a real benchy .vir (VIRC byte planes, same as the viewer) ----
const virPath = path.join(__dirname, '..', '..', 'target', 'benchy.vir');
if (!fs.existsSync(virPath)) { console.error('missing target/benchy.vir — slice first'); process.exit(2); }
const bytes = fs.readFileSync(virPath);
const dv = new DataView(bytes.buffer, bytes.byteOffset, bytes.length);
const layerCount = dv.getUint32(8, true);
const totalPackets = dv.getUint32(12, true);
let cur = 24;
const layerTable = [];
for (let l = 0; l < layerCount; l++) {
  const lIdx = dv.getUint32(cur, true);
  const firstPkt = dv.getUint32(cur + 4, true);
  const pktCnt = dv.getUint32(cur + 8, true);
  const zNm = dv.getUint32(cur + 16, true) + dv.getUint32(cur + 20, true) * 4294967296;
  layerTable.push({ layerIndex: lIdx, zMm: zNm / 1000000.0, packetOffset: firstPkt, packetCount: pktCnt });
  cur += 32;
}
// byte-plane blocks
const blocks = [];
while (cur + 16 <= bytes.length) {
  if (bytes.readUInt32BE ? false : false) break;
  const magic = String.fromCharCode(bytes[cur], bytes[cur + 1], bytes[cur + 2], bytes[cur + 3]);
  if (magic === 'VEND' || magic !== 'VPB1') break;
  const count = dv.getUint32(cur + 4, true);
  const encLen = dv.getUint32(cur + 8, true);
  blocks.push({ firstPacket: blocks.reduce((a, b) => a + b.packetCount, 0), packetCount: count, payloadOffset: cur + 16 });
  cur += 16 + encLen;
}
function packetView(pi) {
  let acc = 0;
  for (const b of blocks) {
    if (pi < acc + b.packetCount) {
      const raw = Buffer.alloc(108);
      for (let bi = 0; bi < 108; bi++) raw[bi] = bytes[b.payloadOffset + bi * b.packetCount + (pi - acc)];
      return new DataView(raw.buffer, raw.byteOffset, raw.length);
    }
    acc += b.packetCount;
  }
  throw new Error('packet oob ' + pi);
}
// expose getVirPacketView + parsedLayers shape expected by getLayerMoves
global.getVirPacketView = packetView;
const parsedLayers = layerTable.map((e) => ({ z: e.zMm, packetOffset: e.packetOffset, packetCount: e.packetCount }));
// patch module-scope parsedLayers: re-require trick — set via eval in lib context is complex;
// instead drive the public path: getLayerMoves reads module-scope parsedLayers. We replicate:
// call the builder through a shimmed context by evaluating lib with our parsedLayers.
global.__parsedLayers = parsedLayers;
// Full context via the viewer's own parser (same fields, same decoder).
const pblocks = [];
{
  let cIdx = 24 + layerCount * 32;
  const pEnd = bytes.length - 8;
  for (const e of layerTable) {
    if (e.packetCount === 0) continue;
    // parseVirPacketBlock lives in main.js; call it after lib load below.
    pblocks.push({ entry: e, offset: cIdx });
    // advance past this block: 16 header + count*108 payload
    const cnt = e.packetCount;
    cIdx += 16 + cnt * 108;
    if (cIdx > pEnd + 16) break;
  }
}
global.__virCtx = { packetBlocks: [], totalPackets, bytes, packetCodec: 1 };
global.__pendingBlocks = pblocks;
global.__layerTable = layerTable;
global.__bytes = bytes;
const P2 = require('/tmp/probe_lib.js');
// Build packetBlocks with the viewer's own parser (extracted from main.js).
{
  // parseVirPacketBlock is module-scope in the probe lib (extracted); reach via fresh require trick:
  const libSrc2 = fs.readFileSync('/tmp/probe_lib.js', 'utf8');
  // simpler: reimplement the 16-byte header walk (magic VPB1, count, encLen==count*108):
  let cIdx = 24 + layerCount * 32;
  const pEnd = bytes.length - 8;
  const pblocks = [];
  let firstPacket = 0;
  for (const e of layerTable) {
    if (e.packetCount === 0) { firstPacket += 0; continue; }
    const magic = String.fromCharCode(bytes[cIdx], bytes[cIdx+1], bytes[cIdx+2], bytes[cIdx+3]);
    if (magic !== 'VPB1') throw new Error('bad block magic at ' + cIdx + ': ' + magic);
    const cnt = new DataView(bytes.buffer, bytes.byteOffset + cIdx + 4, 4).getUint32(0, true);
    const enc = new DataView(bytes.buffer, bytes.byteOffset + cIdx + 8, 4).getUint32(0, true);
    if (enc !== cnt * 108) throw new Error('bad encLen');
    pblocks.push({ firstPacket, packetCount: cnt, payloadOffset: cIdx + 16, endOffset: cIdx + 16 + enc });
    firstPacket += cnt;
    cIdx += 16 + enc;
  }
  global.__virCtx.packetBlocks = pblocks;
}

// ---- run: build layer, scrub intra, compare nozzle vs drawn tip ----
const L = Math.min(layerArg, parsedLayers.length - 1);
let entry;
try {
  const moves0 = P2.getLayerMoves(L);
  console.log(`L${L} moves=${moves0.length}`);
  entry = P2.buildLayerVolumetricMesh(L,
    { outerWall: true, innerWall: true, infill: true, solidSkin: true, bridge: true, overhang: true, support: true, skirt: true, travel: true },
    true, true, false, 215, 25, true);
} catch (e) { console.error('BUILD THREW: ' + e.message); console.error(e.stack.split('\n').slice(0,8).join('\n')); process.exit(4); }
if (!entry) { console.error('FAIL: builder returned null'); process.exit(1); }
if (!entry.extrusionMesh) { console.error(`FAIL: no extrusion mesh (moves=${entry.moves.length} extVerts booked=${entry.totalExtrusionVerts})`); process.exit(1); }
const pos = entry.extrusionMesh.geometry.attrs.position.array;
console.log(`layer ${L}: moves=${entry.moves.length} extVerts=${pos.length / 3} total=${entry.totalExtrusionVerts}`);

let fails = 0;
// ownership: rebuild per-move vert ranges from the entry's cumulative counts
// (move m owns (prevCum .. cum]); the drawn vertex v-1 belongs to the move
// whose range contains it; the nozzle's move is st.move.
for (const intra of [0.0, 0.25, intraArg, 0.75, 1.0]) {
  const st = P2.computeLayerDrawState(entry, intra);
  const v = st.extVerts - (st.extVerts % 3);
  // flat-array indexing: vertex i starts at 3*i; last drawn vertex is v-1
  const dx = v > 0 ? pos[3 * v - 3] : NaN, dy = v > 0 ? pos[3 * v - 2] : NaN, dz = v > 0 ? pos[3 * v - 1] : NaN;
  const nd = Math.hypot(dx - st.x, dy - st.y, dz - st.z);
  let owner = -1;
  for (let m = 0; m < entry.moves.length; m++) {
    const prev = m > 0 ? entry.moveCumExtrusionVerts[m - 1] : 0;
    if (v - 1 >= prev && v - 1 < entry.moveCumExtrusionVerts[m]) { owner = m; break; }
  }
  const nm = entry.moves.indexOf(st.move);
  // position truth: nearest move-midpoint to the drawn vertex
  let nearM = -1, nearD = 1e18;
  if (v > 0) {
    for (let m = 0; m < entry.moves.length; m += 7) {
      const mm = entry.moves[m];
      const d = Math.hypot((mm.x1 + mm.x2) / 2 - dx, (mm.y1 + mm.y2) / 2 - dy, (mm.z1 + mm.z2) / 2 - dz);
      if (d < nearD) { nearD = d; nearM = m; }
    }
    for (let m = Math.max(0, nearM - 7); m < Math.min(entry.moves.length, nearM + 8); m++) {
      const mm = entry.moves[m];
      const d = Math.hypot((mm.x1 + mm.x2) / 2 - dx, (mm.y1 + mm.y2) / 2 - dy, (mm.z1 + mm.z2) / 2 - dz);
      if (d < nearD) { nearD = d; nearM = m; }
    }
  }
  // NOTE (probe limitation): the last drawn vertex of a triangle-soup cut is a
  // ring corner, not the centerline tip — up to half a bead width + one ring
  // step away. The MEANINGFUL assertion is owner === nm (same move), plus
  // dist < 2mm (same neighborhood). A 29mm gap with owner !== nm proves the
  // cumulative counts attribute verts to the wrong move.
  // Boundary tolerance: when intra lands exactly on a move boundary (frac==0),
  // the tip is the previous move's end == the nozzle move's start (same joint
  // point, contiguous moves). Geometrically identical; count it as OK.
  const ok = v === 0 ? true : ((owner === nm || owner === nm - 1) && nd < 0.5);
  console.log(`intra=${intra.toFixed(2)} drawVerts=${v} nozzleMove=${nm} ownerMove=${owner} TRUEpos~${nearM}(d=${v === 0 ? '-' : nearD.toFixed(1)}) nozzle=(${st.x.toFixed(2)},${st.y.toFixed(2)},${st.z.toFixed(2)}) drawnTip=(${Number(dx).toFixed(2)},${Number(dy).toFixed(2)},${Number(dz).toFixed(2)}) dist=${v === 0 ? '-' : nd.toFixed(1)} ${ok ? 'OK' : 'DESYNC'}`);
  if (!ok) fails++;
}
// monotonicity of cumulative counts (the flicker source: non-monotonic => drawRange jumps back)
let mono = true;
for (let m = 1; m < entry.moves.length; m++) {
  if (entry.moveCumExtrusionVerts[m] < entry.moveCumExtrusionVerts[m - 1]) {
    console.log(`NON-MONOTONIC at move ${m}: ${entry.moveCumExtrusionVerts[m - 1]} -> ${entry.moveCumExtrusionVerts[m]}`);
    mono = false; fails++;
    if (fails > 5) break;
  }
}
console.log(mono ? 'cumulative counts monotonic OK' : 'CUMULATIVE NON-MONOTONIC');
process.exit(fails ? 1 : 0);
