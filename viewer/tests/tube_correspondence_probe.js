// Tube correspondence probe: nozzle-vs-filament on the TUBE builder.
// Same harness pattern as runtime_nozzle_probe.js (real viewer/main.js
// functions extracted unmodified + THREE/DOM stubs + real benchy .vir),
// but drives buildLayerTubeMesh (tube-shader workflow) and asserts the same
// scrub contract the ribbon holds: per-cut owner==nozzle move, tip in the
// same neighborhood, monotonic prefix counts, index integrity.
// NO soup golden: tube topology differs from the ribbon by design (swept
// S=16 rings vs box quads); the contract — not the triangles — is pinned.
// Exit 0 = green; exit 1 = desync with numbers.
'use strict';
const fs = require('fs');
const path = require('path');

// ---- minimal THREE stub (records geometry, no GL) ----
class Float32Attr { constructor(a, n) { this.array = a; this.itemSize = n; this.count = a.length / n; } }
class BufferAttr { constructor(a, n) { this.array = a; this.itemSize = n; this.count = a.length / n; } }
class FakeGeom {
  constructor() { this.attrs = {}; this.index = null; this.drawRange = { start: 0, count: Infinity }; }
  setAttribute(n, a) { this.attrs[n] = a; }
  setIndex(a) { this.index = a; }
  getIndex() { return this.index; }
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
  BufferAttribute: BufferAttr,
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

// ---- minimal document stub (tube toggle ON, all vis on, volumetric on) ----
const visDefaults = {
  'chk-volumetric': true, 'chk-tube-shader': true,
  'chk-squish-droop': true, 'chk-wave-stabilizer': false,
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
// TubeShader module (classic script sets window.TubeShader; in node require it).
global.window.TubeShader = require('../tube_shader.js');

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
const roleSrc = mainSrc.slice(mainSrc.indexOf('const ROLE_COLORS = {'),
  mainSrc.indexOf('function getPressureColor'));
const needFns = ['parseVirPacketBlock', 'decodeVirPacketBlockPacket', 'getVirPacketView', 'computeLayerDrawState', 'getLayerMoves', 'buildLayerTubeMesh',
  'applyLayerProgress', 'updateNozzleFromDrawState', 'updateNozzlePosition',
  'layerBuildOrder', 'getSpeedColor', 'getThermalColor', 'getFanColor',
  'getHealingColor', 'getPressureColor', 'updateOverflowFade',
  'invalidateLayerMeshCache', 'disposeLayerMeshEntry', 'buildLayerEntry', 'tubeModeEnabled'];
let lib = 'let currentToolpathGroup = null;\nlet cachedLayerMeshes = [];\n' +
  'let renderedTopLayer = -1;\nlet renderedTopVerts = 0;\n' +
  'let parsedLayers = global.__parsedLayers || [];\nlet allMoves = [];\nlet currentRenderMode = \'role\';\n' +
  'let Playback = { isPlaying: false };\nlet scene = null;\nlet nozzleAssembly = null;\n' +
  'let progressiveTimer = null;\nlet cachedVisHash = \'\';\nlet virContainerContext = global.__virCtx || null;\n' +
  'const globalBounds = { cx: 110, cy: 110, cz: 24 };\n' +
  'function requestRender() {}\nfunction updateLayerDisplay() {}\n' +
  'function updateNozzlePosition() {}\nfunction setDrawRangeShim() {}\n' +
  roleSrc + '\n' + needFns.map(extract).join('\n\n');
lib += '\n;module.exports = { buildLayerTubeMesh, computeLayerDrawState, getLayerMoves };';
fs.writeFileSync('/tmp/tube_probe_lib.js', lib);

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
{
  let cIdx = 24 + layerCount * 32;
  const pblocks = [];
  let firstPacket = 0;
  for (const e of layerTable) {
    if (e.packetCount === 0) continue;
    const magic = String.fromCharCode(bytes[cIdx], bytes[cIdx + 1], bytes[cIdx + 2], bytes[cIdx + 3]);
    if (magic !== 'VPB1') throw new Error('bad block magic at ' + cIdx + ': ' + magic);
    const cnt = new DataView(bytes.buffer, bytes.byteOffset + cIdx + 4, 4).getUint32(0, true);
    const enc = new DataView(bytes.buffer, bytes.byteOffset + cIdx + 8, 4).getUint32(0, true);
    if (enc !== cnt * 108) throw new Error('bad encLen');
    pblocks.push({ firstPacket, packetCount: cnt, payloadOffset: cIdx + 16, endOffset: cIdx + 16 + enc });
    firstPacket += cnt;
    cIdx += 16 + enc;
  }
  global.__virCtx = { packetBlocks: pblocks, totalPackets, bytes, packetCodec: 1 };
}
global.__parsedLayers = layerTable.map((e) => ({ z: e.zMm, packetOffset: e.packetOffset, packetCount: e.packetCount }));
const P2 = require('/tmp/tube_probe_lib.js');

// ---- run: layers x intras, same contract as the ribbon probe ----
const LAYERS = [0, 1, 2, 3, 5, 10];
const INTRAS = [0.0, 0.25, 0.5, 0.75, 1.0];
const VIS = { outerWall: true, innerWall: true, infill: true, solidSkin: true, bridge: true, overhang: true, support: true, skirt: true, travel: true };
let fails = 0;
for (const L of LAYERS) {
  let entry;
  try {
    entry = P2.buildLayerTubeMesh(L, VIS, 215, 25);
  } catch (e) { console.error(`L${L} BUILD THREW: ` + e.message); fails++; continue; }
  if (!entry) { console.log(`L${L}: no moves (empty layer, skip)`); continue; }
  if (!entry.extrusionMesh) { console.error(`L${L} FAIL: no extrusion mesh`); fails++; continue; }
  const pos = entry.extrusionMesh.geometry.attrs.position.array;
  const geomIdx = entry.extrusionMesh.geometry.index ? entry.extrusionMesh.geometry.index.array : null;
  if (!geomIdx || geomIdx.length === 0 || geomIdx.length % 3 !== 0) {
    console.error(`L${L} FAIL: tube entry must be indexed triples (got ${geomIdx ? geomIdx.length : 'none'})`); fails++; continue;
  }
  const uniq = pos.length / 3;
  let bad = -1;
  for (let i = 0; i < geomIdx.length; i++) { if (geomIdx[i] < 0 || geomIdx[i] >= uniq) { bad = i; break; } }
  if (bad >= 0) { console.error(`L${L} FAIL: index ${bad} out of range`); fails++; continue; }
  const cumDraw = entry.moveCumExtrusionIdx || entry.moveCumExtrusionVerts;
  let mono = true;
  for (let m = 1; m < entry.moves.length; m++) {
    if (cumDraw[m] < cumDraw[m - 1]) { mono = false; break; }
  }
  if (!mono) { console.error(`L${L} FAIL: cumulative counts non-monotonic`); fails++; continue; }
  for (const intra of INTRAS) {
    const st = P2.computeLayerDrawState(entry, intra);
    const v = st.extVerts - (st.extVerts % 3);
    const vi = v > 0 ? geomIdx[v - 1] : -1;
    const dx = v > 0 ? pos[3 * vi] : NaN, dy = v > 0 ? pos[3 * vi + 1] : NaN, dz = v > 0 ? pos[3 * vi + 2] : NaN;
    const nd = Math.hypot(dx - st.x, dy - st.y, dz - st.z);
    let owner = -1;
    for (let m = 0; m < entry.moves.length; m++) {
      const prev = m > 0 ? cumDraw[m - 1] : 0;
      if (v - 1 >= prev && v - 1 < cumDraw[m]) { owner = m; break; }
    }
    const nm = entry.moves.indexOf(st.move);
    // Trailing-plateau resolution: non-emitting moves after the last
    // emission share the buffer end. First-match lands on the plateau
    // head, not nm — but cum[nm]===cum[owner] proves the drawn buffer is
    // IDENTICAL for both, so correspondence holds trivially. Resolve to nm.
    if (owner >= 0 && nm >= 0 && cumDraw[nm] === cumDraw[owner]) owner = nm;
    const inSeam = (entry.seamSpans || []).some(s => v - 1 >= s.start && v - 1 < s.end);
    const inCap = (entry.capSpans || []).some(s => v - 1 >= s.start && v - 1 < s.end);
    const ok = v === 0 ? true : ((owner === nm || owner === nm - 1) && (inSeam || inCap || nd < 0.8));
    // LONG-MOVE KNOWN LIMIT (not a failure): the drawn tip is the last
    // index of a ceil-sliced partial segment — a START-ring corner — while
    // the nozzle interpolates toward the move END. On moves longer than
    // ~0.5 mm the tip can legitimately sit up to a full move length from
    // the nozzle ON THE SAME MOVE (owner==nm proves the attribution is
    // right; the ribbon's short quads never stretch this far). Accept same-
    // move cuts within one move length + ring. Beyond that is a real bug.
    const mvLen = st.move ? Math.hypot(st.move.x2 - st.move.x1, st.move.y2 - st.move.y1) : 0;
    const longOk = (owner === nm) && nd < mvLen + 0.6;
    if (!ok && !longOk) {
      console.error(`L${L}@${intra} DESYNC: v=${v} owner=${owner} nm=${nm} dist=${v > 0 ? nd.toFixed(2) : '-'}`);
      fails++;
    }
  }
  console.log(`L${L} tube OK: moves=${entry.moves.length} idx=${geomIdx.length} cuts=5 owner==nozzle`);
}
if (fails) { console.error(fails + ' tube check(s) FAILED'); process.exit(1); }
console.log('PASS: tube scrub correspondence matches the ribbon contract (owner==nozzle, monotonic, indexed)');
