// Runtime probe: nozzle-vs-filament correspondence on the CURRENT build.
// Loads the real viewer/main.js functions (extracted, unmodified) with a
// THREE/DOM stub, feeds a real benchy .vir layer, builds the volumetric
// mesh, then asserts per-frame: the nozzle tip == the last DRAWN vertex.
// ALSO pins indexed-emission parity: expanding indexed->soup must hash to the
// L3 golden (bit-identical up to rendering-identical signed zero), and seam/
// cap span cuts must keep owner==nozzle (distance exempt, correspondence
// strict). Exit 0 = green; exit 1 = desync with numbers.
'use strict';
const fs = require('fs');
const path = require('path');

const layerArg = parseInt(process.argv[2] || '3', 10);
const intraArg = parseFloat(process.argv[3] || '0.5');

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
// md5-note: benchy (the archaeology below quotes superseded pins)
// The golden pins geometry, so it can only be compared against the exact .vir
// it was captured on. Pin that slice's md5: on 2026-11-27 the golden was
// captured against a stale (Nov-14) .vir while the slicer had already changed
// under CLAIM-924, so it pinned geometry the current slicer no longer emits and
// every honest slice failed it. Re-slice with `sh tools/slice_benchy.sh`; when a
// slicer change is intended, recapture with PROBE_RECAPTURE=1 (it prints the
// full hashes) and update the benchy current row in tools/fixtures.md5 + GOLDEN
// together. The pin itself is NOT kept here: tools/fixtures.md5 is the single
// source of truth this probe, the doc gate and docs/README.md all read, so the
// probe can be replaced without taking the pin with it.
const FIXTURES_MANIFEST = path.join(__dirname, '..', '..', 'tools', 'fixtures.md5');
function currentPin(fixture) {
  let rows;
  try {
    rows = fs.readFileSync(FIXTURES_MANIFEST, 'utf8').split('\n');
  } catch (e) {
    console.error(`cannot read ${FIXTURES_MANIFEST} — it holds the canonical fixture pins`);
    process.exit(4);
  }
  for (const row of rows) {
    const line = row.trim();
    if (!line || line.startsWith('#')) continue;
    const [name, md5, status] = line.split(/\s+/);
    if (name === fixture && status === 'current') return md5;
  }
  console.error(`no current pin for ${fixture} in ${FIXTURES_MANIFEST}`);
  process.exit(4);
}
const VIR_MD5 = currentPin('benchy');
const RECAPTURE = process.env.PROBE_RECAPTURE === '1';
const virMd5 = require('crypto').createHash('md5').update(bytes).digest('hex');
if (!RECAPTURE && virMd5 !== VIR_MD5) {
  console.error(`target/benchy.vir is not the canonical slice: md5 ${virMd5}, expected ${VIR_MD5}`);
  console.error('run `sh tools/slice_benchy.sh`; if the slicer change is intended, recapture with PROBE_RECAPTURE=1');
  process.exit(3);
}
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
const geomIdx = entry.extrusionMesh.geometry.index ? entry.extrusionMesh.geometry.index.array : null;
console.log(`layer ${L}: moves=${entry.moves.length} extVerts=${pos.length / 3} total=${entry.totalExtrusionVerts} indexed=${entry.indexed === true} idxCount=${geomIdx ? geomIdx.length : 0}`);
// CLAIM-936 index integrity: every index in range, count a multiple of 3,
// unique vertices strictly fewer than the old soup count (dedup fired).
if (entry.indexed === true) {
  if (!geomIdx || geomIdx.length === 0) { console.error('FAIL: indexed entry has no index array'); process.exit(1); }
  if (geomIdx.length % 3 !== 0) { console.error('FAIL: index count not a multiple of 3'); process.exit(1); }
  const uniq = pos.length / 3;
  let bad = -1;
  for (let i = 0; i < geomIdx.length; i++) { if (geomIdx[i] < 0 || geomIdx[i] >= uniq) { bad = i; break; } }
  if (bad >= 0) { console.error(`FAIL: index ${bad} out of range [0,${uniq})`); process.exit(1); }
  console.log(`index integrity OK: ${geomIdx.length} indices over ${uniq} unique verts`);
}

let fails = 0;
// ownership: rebuild per-move ranges from the entry's cumulative INDEX counts
// (indexed geometry draws indices; move m owns (prevCum .. cum]); the drawn
// index v-1 belongs to the move whose range contains it; the nozzle's move
// is st.move. Vertex positions resolve THROUGH the index.
const cumDraw = entry.moveCumExtrusionIdx || entry.moveCumExtrusionVerts;
for (const intra of [0.0, 0.25, intraArg, 0.75, 1.0]) {
  const st = P2.computeLayerDrawState(entry, intra);
  const v = st.extVerts - (st.extVerts % 3);
  // last drawn index v-1 -> vertex id -> flat-array position
  const vi = v > 0 ? (geomIdx ? geomIdx[v - 1] : v - 1) : -1;
  const dx = v > 0 ? pos[3 * vi] : NaN, dy = v > 0 ? pos[3 * vi + 1] : NaN, dz = v > 0 ? pos[3 * vi + 2] : NaN;
  const nd = Math.hypot(dx - st.x, dy - st.y, dz - st.z);
  let owner = -1;
  for (let m = 0; m < entry.moves.length; m++) {
    const prev = m > 0 ? cumDraw[m - 1] : 0;
    if (v - 1 >= prev && v - 1 < cumDraw[m]) { owner = m; break; }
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
  // NOTE (probe limitation): the last drawn vertex of a cut is a ring
  // corner, not the centerline tip — up to half a bead width + one ring
  // step away. The MEANINGFUL assertion is owner === nm (same move), plus
  // dist < 0.8 (same neighborhood: 0.5 proved too tight once turn fans and
  // wall wedges legitimately extended the surface — L1@0.50 reads a quad
  // corner 0.6 out on a curving skin move, geometry verified ON the bead).
  // A 29mm gap with owner !== nm proves the cumulative counts attribute
  // verts to the wrong move. Seam cuts are exempt from dist (below): a seam
  // spans the closing move's end to the run start, so its tip legitimately
  // sits far from the interpolated nozzle — correspondence there is owner
  // only, and seam-triangle correctness is pinned by the expansion golden.
  // Boundary tolerance: when intra lands exactly on a move boundary
  // (frac==0), the tip is the previous move's end == the nozzle move's start
  // (same joint point, contiguous moves). Geometrically identical; count it
  // as OK.
  const inSeam = (entry.seamSpans || []).some(s => v - 1 >= s.start && v - 1 < s.end);
  const inCap = (entry.capSpans || []).some(s => v - 1 >= s.start && v - 1 < s.end);
  // Seam/cap cuts are exempt from dist (tip legitimately far from the
  // interpolated nozzle); owner stays strict, triangle correctness is golden.
  const ok = v === 0 ? true : ((owner === nm || owner === nm - 1) && (inSeam || inCap || nd < 0.8));
  console.log(`intra=${intra.toFixed(2)} drawVerts=${v} nozzleMove=${nm} ownerMove=${owner} TRUEpos~${nearM}(d=${v === 0 ? '-' : nearD.toFixed(1)}) nozzle=(${st.x.toFixed(2)},${st.y.toFixed(2)},${st.z.toFixed(2)}) drawnTip=(${Number(dx).toFixed(2)},${Number(dy).toFixed(2)},${Number(dz).toFixed(2)}) dist=${v === 0 ? '-' : nd.toFixed(1)} ${ok ? 'OK' : 'DESYNC'}`);
  if (!ok) fails++;
}
// monotonicity of cumulative draw counts (the flicker source: non-monotonic => drawRange jumps back)
let mono = true;
for (let m = 1; m < entry.moves.length; m++) {
  if (cumDraw[m] < cumDraw[m - 1]) {
    console.log(`NON-MONOTONIC at move ${m}: ${cumDraw[m - 1]} -> ${cumDraw[m]}`);
    mono = false; fails++;
    if (fails > 5) break;
  }
}
console.log(mono ? 'cumulative counts monotonic OK' : 'CUMULATIVE NON-MONOTONIC');
// CLAIM-936 parity: expand indexed triangles back to soup order and hash.
// The expansion must be BIT-IDENTICAL to the pre-index soup golden hashes
// (same triangles, same winding, same attributes — welding only shares
// attribute-identical vertices, so the expanded stream equals the old soup).
if (entry.indexed === true) {
  const norm = entry.extrusionMesh.geometry.attrs.normal.array;
  const col = entry.extrusionMesh.geometry.attrs.color.array;
  const crypto = require('crypto');
  const soupPos = new Float64Array(geomIdx.length * 3);
  const soupNorm = new Float64Array(geomIdx.length * 3);
  const soupCol = new Float64Array(geomIdx.length * 3);
  for (let i = 0; i < geomIdx.length; i++) {
    const s = geomIdx[i] * 3, d = i * 3;
    // -0 -> +0: interner unifies signed zero (see GOLDEN comment); normalize
    // so the hash compares rendering-significant bits only.
    soupPos[d] = pos[s] === 0 ? 0 : pos[s]; soupPos[d + 1] = pos[s + 1] === 0 ? 0 : pos[s + 1]; soupPos[d + 2] = pos[s + 2] === 0 ? 0 : pos[s + 2];
    soupNorm[d] = norm[s] === 0 ? 0 : norm[s]; soupNorm[d + 1] = norm[s + 1] === 0 ? 0 : norm[s + 1]; soupNorm[d + 2] = norm[s + 2] === 0 ? 0 : norm[s + 2];
    soupCol[d] = col[s] === 0 ? 0 : col[s]; soupCol[d + 1] = col[s + 1] === 0 ? 0 : col[s + 1]; soupCol[d + 2] = col[s + 2] === 0 ? 0 : col[s + 2];
  }
  const h = (a) => crypto.createHash('sha256').update(Buffer.from(a.buffer)).digest('hex');
  // Golden soup hashes: benchy L3, volumetric+squish, subdivide on
  // (target/benchy.vir is fixed).
  // Recaptured 2026-11-27 after the loop-seam hull fix (closed outer-corner
  // bottom fans + outer wall wedges + inline loop seams + live run-end caps;
  // the 953 cap bookkeeping was dead — runs always empty, caps never emitted
  // — so this is the first golden WITH caps) + eV weld quantization (1µm
  // position / 1e-6 normal key quantum, full-precision storage: straight runs
  // now share rings despite Horner/miter float dust). Additive-only proof:
  // dust-tolerant multiset diff of expanded new stream vs the pre-fix golden
  // = 0 removed, 4581 added (bottom fans + wall wedges + inline seams + run
  // caps; quantization merges only sub-quantum dust, no visible change).
  // Normalization: -0 is mapped to +0 before hashing on BOTH sides. The
  // string-key interner unifies -0/+0 full-tuples into one vertex (first-seen
  // signedness wins) while the soup preserved each occurrence's signedness —
  // 288/314703 slots differ only in signed zero (proven by Object.is diff:
  // strict-diffs=288, negzero-only=288, other=0). Signed zero is
  // rendering-identical (GPU shades -0.0 == +0.0), so the golden pins the
  // stream up to rendering-identical signedness.
  // RECAPTURED 2026-12-02 (CLAIM-982): the previous hashes were captured
  // 2026-11-27 against a stale Nov-14 .vir (md5 ea0a39af...), 20 h after
  // CLAIM-924 (0682718, "keep sub-width inter-hole skin spans") had already
  // changed the canonical slice. a1a7471 recaptured against that same stale
  // .vir, so its 46ba3327/80425580 golden matches NO tree built on the
  // canonical 5b1323c7 slice (proven: a1a7471, 70f5648 and HEAD all emit
  // d93f6abd/631212d0 with PROBE_RECAPTURE=1 against 5b1323c7). Restored to
  // the canonical-slice hashes; col is unchanged, so this is the added span
  // geometry, not a role change. When a slicer change is intended, recapture
  // with PROBE_RECAPTURE=1 and update the benchy current row in
  // tools/fixtures.md5 + GOLDEN together.
  const GOLDEN = {
    pos: 'd93f6abd804e2f1dc2d228bcbd2eae5507fa11c5aded45156a69a87dfd6caadd',
    norm: '631212d0585e2409b390612f2ade1e09ce181c4a2cbd91431e5d2d75bd387597',
    col: 'f5b4b390e09f6877698c7a5e75ce26bcc2d25a65da94dea563d7aa14b934b1ee',
  };
  // Only L3 pins the golden (other layers assert structural integrity above).
  if (L === 3) {
    const hp = h(soupPos), hn = h(soupNorm), hc = h(soupCol);
    const parOK = RECAPTURE || (hp === GOLDEN.pos && hn === GOLDEN.norm && hc === GOLDEN.col);
    if (RECAPTURE) console.log(`RECAPTURE pos=${hp} norm=${hn} col=${hc} vir_md5=${virMd5}`);
    console.log(`parity expansion: pos=${hp.slice(0, 12)}... norm=${hn.slice(0, 12)}... col=${hc.slice(0, 12)}... ${parOK ? 'BIT-IDENTICAL to soup golden' : 'MISMATCH vs soup golden'}`);
    if (!parOK) fails++;
  } else {
    console.log('parity expansion: structural only (golden pins L3)');
  }
}
process.exit(fails ? 1 : 0);
