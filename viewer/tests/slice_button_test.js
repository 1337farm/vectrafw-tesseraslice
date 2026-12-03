// Regression test: the viewer has a Slice button that uploads an STL to the
// local slice API (tools/serve.py) and loads the resulting .vir, while the
// benchy.vir default autoload is unchanged.
//
// Run: node viewer/tests/slice_button_test.js   (exit 0 = pass)
'use strict';
const fs = require('fs');
const path = require('path');

const html = fs.readFileSync(path.join(__dirname, '..', 'index.html'), 'utf8');
const js = fs.readFileSync(path.join(__dirname, '..', 'main.js'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { failures++; console.error('FAIL - ' + name); }
}

check('index.html has #file-stl accepting .stl', /<input[^>]*id="file-stl"[^>]*accept="\.stl"/.test(html));
check('index.html has #btn-slice-benchy button', /id="btn-slice-benchy"/.test(html));
check('index.html keeps the .vir file picker', /id="file-picker"[^>]*accept="\.vir"/.test(html));
check('centered loading overlay removed from the view (no #loading-indicator)', !/loading-indicator|loading-text/.test(html));
check('no corner pill either (#slice-status fully removed)', !/slice-status/.test(html) && !/slice-status/.test(js));
check('status swaps into the playback badge #paf-text via __statusOverride',
  /function showLoading[\s\S]*__statusOverride/.test(js) && /getElementById\('paf-text'\)/.test(js));
check('badge text has a clean line break (role newline speed) + pre-line CSS',
  /`\$\{roleName\}\\n\$\{spd\} mm\/s`/.test(js) && /#paf-text \{[\s\S]*?white-space:\s*pre-line/.test(html));
check('slicing pulses the BADGE only — slider thumbs do NOT pulse',
  /body\.slicing-active #playback-active-feature/.test(html) && !/slicing-active[^}]*slider-thumb/.test(html) && !/slicing-active[^}]*range-thumb/.test(html));
check('slicing-active class set on live-slice start and cleared on completion',
  /beginLiveSlice[\s\S]*classList\.add\('slicing-active'\)/.test(js) && /classList\.remove\('slicing-active'\)/.test(js));
check('during slicing the top bound never exceeds the newest INGESTED layer',
  /function pumpStreamedLayers[\s\S]*slider\.max = String\(tip\)/.test(js));
check('thumb follows latest layer ONLY when no manual hold (gated auto-follow)',
  /function pumpStreamedLayers[\s\S]*if \(!manualLayerHold\) \{\s*slider\.value = String\(tip\);/.test(js) &&
  /function pumpStreamedLayers[\s\S]*vSlider\.max = String\(tip\);/.test(js));
check('numeric readout uses held value (clamped to ingested range), not stream tip',
  /function pumpStreamedLayers[\s\S]*const held = Math\.max\(0, Math\.min\(parseInt\(slider\.value\) \|\| 0, tip\)\)[\s\S]*textContent = String\(held\)/.test(js));
check('slice start sets slider bound to 0; completion opens it to the full layer count',
  /beginLiveSlice[\s\S]*slider\.max = '0'/.test(js) && /streamState\.totalLayers - 1/.test(js));
check('playback bar compact: padding 6px 12px, gap 10px',
  /#playback-bar \{[\s\S]*?padding: 6px 12px;[\s\S]*?gap: 10px;/.test(html));
check('playback buttons compact: 34px, label font 0.85rem',
  /\.playback-btn \{[\s\S]*?width: 34px;[\s\S]*?font-size: 0\.85rem;/.test(html));
check('layer details strictly single-line (slider-header + badge container nowrap)',
  /\.slider-header \{[\s\S]*?white-space: nowrap;/.test(html) && /#playback-active-feature \{[\s\S]*?white-space: nowrap;/.test(html));
check('instant (non-streaming) loads skip the layer-add animation (buildToolpathMeshes(..., true))',
  /function buildToolpathMeshes\([^)]*instant = false\)/.test(js) && /if \(!instant && performance\.now\(\)/.test(js) &&
  /buildToolpathMeshes\(parseInt\(slider\.value\), 1\.0, true\)/.test(js));
check('nozzle rests at the TOP layer after load/slice (restNozzleAtTop on all completion paths)',
  /function restNozzleAtTop\(/.test(js) && (js.match(/restNozzleAtTop\(\)/g) || []).length >= 3);

check('main.js wires #file-stl change handler', /getElementById\('file-stl'\)\.addEventListener\('change'/.test(js));
check('main.js wires #btn-slice-benchy click handler', /getElementById\('btn-slice-benchy'\)\.addEventListener\('click'/.test(js));
check('main.js starts streaming jobs via /api/slice/start', /\/api\/slice\/start\?/.test(js));
check('main.js follows SSE progress via EventSource /api/slice/progress?job=', /EventSource\('\/api\/slice\/progress\?job='/.test(js));
check('main.js downloads the .vir via /api/slice/result?job=', /\/api\/slice\/result\?job='/.test(js));
check('direct .vir loads still use loadAndDisplayFile (file picker path)', /reader\.onload = \(\) => loadAndDisplayFile\(/.test(js));
const sliceAndLoadBody = (js.match(/function sliceAndLoad\([\s\S]*?\n\}/) || [''])[0];
check('sliceAndLoad does NOT reload geometry after streaming (no loadAndDisplayFile inside)', !/loadAndDisplayFile/.test(sliceAndLoadBody));
check('index.html has #btn-save-vir (download artifact only)', /id="btn-save-vir"/.test(html));
check('main.js wires #btn-save-vir download handler', /getElementById\('btn-save-vir'\)\.addEventListener\('click'/.test(js));
check('benchy default autoload unchanged (/target/benchy.vir fallback list)',
  /\/target\/benchy\.vir/.test(js) && /'benchy\.vir'/.test(js));
check('main.js has parseStlZBounds + estLayerCount + prepareForSlice (pre-slice layer math)',
  /function parseStlZBounds\(/.test(js) && /function estLayerCount\(/.test(js) && /function prepareForSlice\(/.test(js));
check('estLayerCount mirrors slicer formula ceil(max(zmax-zmin,h)/h), min 1',
  /Math\.max\(1, Math\.ceil\(Math\.max\(zMax - zMin, h\) \/ h\)\)/.test(js));

// Live rendering while slicing
check('beginLiveSlice clamps server-supplied totalLayers (WEB-09, max 100000) to prevent OOM',
  /function beginLiveSlice[\s\S]*Math\.min\(Math\.floor\(totalLayers\)[\s\S]*MAX_LAYERS/.test(js) && /const MAX_LAYERS = 100000/.test(js));

check('main.js has beginLiveSlice + addStreamedLayer + pumpStreamedLayers (queued live render path)',
  /function beginLiveSlice\(/.test(js) && /function addStreamedLayer\(/.test(js) && /function pumpStreamedLayers\(/.test(js));
check('layer events queue into streamState.pending; the pump drains them in frame budget',
  /function addStreamedLayer[\s\S]*streamState\.pending\.push\(\{ li, ev \}\)/.test(js) &&
  /STREAM_PUMP_BUDGET_MS/.test(js) && /requestAnimationFrame\(pumpStreamedLayers\)/.test(js));
check('pump renders via buildToolpathMeshes on the held (clamped) layer, once per batch',
  /function pumpStreamedLayers[\s\S]*buildToolpathMeshes\(held, 1\.0\)/.test(js));
check('beginLiveSlice pre-allocates parsedLayers to the exact total layer count',
  /function beginLiveSlice[\s\S]*new Array\(totalLayers\)/.test(js));
check('ingestStreamedLayer expands VPB1 packet payloads with expandSplinePacketToMoves (same as .vir parse)',
  /function ingestStreamedLayer[\s\S]*packetPayloads[\s\S]*expandSplinePacketToMoves\(/.test(js));
check('progress stream feeds layer events into addStreamedLayer',
  /streamSliceProgress[\s\S]*addStreamedLayer\(ev\)/.test(js));
check('streamed production packets decode exact 108-byte VPB1 payloads',
  /function streamPacketBytesToPkt\([\s\S]*?decodeVectraCoreQuinticPacket108/.test(js) &&
  !/function hexToBytes\(|function streamPacketToPkt\(/.test(js));
check('ingestStreamedLayer expands VPB1 packet payloads with expandSplinePacketToMoves (same as .vir parse)',
  /function addStreamedLayer[\s\S]*packetPayloads[\s\S]*expandSplinePacketToMoves\(/.test(js));
check('streaming accepts only vir-plane-v1 packets_b64; VPR1 and legacy hex decoders are gone',
  /function decodeStreamedPacketPayloads\(/.test(js) &&
  /ev\.packet_encoding !== 'vir-plane-v1'/.test(js) &&
  /decodeVirPacketBlock\(base64ToBytes\(ev\.packets_b64\)\)/.test(js) &&
  !/vir-plane-rle-v1|hexToBytes|streamPacketToPkt/.test(js));
check('legacy chord and role-mapping fallbacks are gone',
  !/ev\.moves|function streamRoleKey\(/.test(js));
check('VIRC requires codec 1 and validates per-layer VPB1 blocks',
  /getUint16\(6, true\)/.test(js) && /packetCodec !== 1/.test(js) &&
  /parseVirPacketBlock\(bytes, curIdx, packetAreaEnd\)/.test(js) && /trailing packet-area data/.test(js));
check('VPB1 VIRC uses random-access packet views for layers and peak speed',
  /function getVirPacketView\(/.test(js) && (js.match(/getVirPacketView\(/g) || []).length >= 5 &&
  !/packetStartOffset|Raw VIRC|\* 132/.test(js));
check('slice requests have no codec negotiation query flags',
  !/[?&](?:packet_)?codec=/.test(js) && !/[?&]packet_encoding=/.test(js));


// Functional: run the extracted helpers on the real benchy STL.
// benchy z range is exactly 0..48.0 mm -> ceil(48/0.228) = 211 layers (= actual .vir count).
const grab = (name) => {
  const m = js.match(new RegExp('function ' + name + '\\([\\s\\S]*?\\n\\}'));
  if (!m) return null;
  return new Function(m[0] + '; return ' + name + ';')();
};
const parseStlZBounds = grab('parseStlZBounds');
const estLayerCount = grab('estLayerCount');
if (parseStlZBounds && estLayerCount) {
  const buf = fs.readFileSync(path.join(__dirname, '..', '..', 'tests', 'fixtures', '3d_benchy.stl'));
  const ab = buf.buffer.slice(buf.byteOffset, buf.byteOffset + buf.byteLength);
  const zb = parseStlZBounds(ab);
  check('parseStlZBounds(benchy.stl) -> z 0..48', !!zb && zb.zMin === 0 && zb.zMax === 48);
  check('estLayerCount(benchy, h=0.228) === 211', estLayerCount(zb.zMin, zb.zMax, 0.228) === 211);
} else {
  check('parseStlZBounds/estLayerCount extractable', false);
}

// Functional: a synthetic production packet (the exact 108-byte .vir payload)
// must decode and expand through the stream path.
(function () {
  const names = ['hornerQuintic', 'mapRoleFromPacket', 'expandSplinePacketToMoves',
                 'decodeVectraCoreQuinticPacket108', 'streamPacketBytesToPkt'];
  const src = names.map(grab).filter(Boolean).join('\n');
  if (!src.includes('streamPacketBytesToPkt')) { check('packet fns extractable', false); return; }
  const scope = new Function(src + '; return { streamPacketBytesToPkt, expandSplinePacketToMoves };')();
  // straight packet: p(u) = (10 + 5u, 20, 0.2), area 0.084, 4000 ticks, role 1
  const buf = new Uint8Array(108);
  const dv = new DataView(buf.buffer);
  const cx = [10, 5, 0, 0, 0, 0], cy = [20, 0, 0, 0, 0, 0], cz = [0.2, 0, 0, 0, 0, 0];
  cx.forEach((v, k) => dv.setFloat32(k * 4, v, true));
  cy.forEach((v, k) => dv.setFloat32(24 + k * 4, v, true));
  cz.forEach((v, k) => dv.setFloat32(48 + k * 4, v, true));
  dv.setFloat32(72, 0.084, true);   // area0
  dv.setUint32(88, 4000, true);      // duration ticks
  dv.setFloat32(92, 1.0, true);      // extruder mm
  dv.setFloat32(96, 215, true);      // temp
  dv.setUint8(100, 128);             // fan
  dv.setUint8(101, 1);               // role code = outer wall
  dv.setUint16(102, 0, true);        // ff flags
  const pkt = scope.streamPacketBytesToPkt(buf);
  const moves = scope.expandSplinePacketToMoves(pkt, 0, 100);
  const last = moves[moves.length - 1];
  check('streamed packet decodes (108B payload) and expands to moves', moves.length >= 1);
  check('expanded move ends at p(1) = (15, 20, 0.2)', Math.abs(last.x2 - 15) < 1e-4 && Math.abs(last.y2 - 20) < 1e-4 && Math.abs(last.z2 - 0.2) < 1e-4);
  check('expanded move is extrusion outerWall', last.isExtrude === true && last.role === 'outerWall');
  check('expanded move preserves ffFlags and roleCode', last.ffFlags === 0 && last.roleCode === 1);
})();

// Functional VPB1 roundtrip: arbitrary payload bits must survive the byte-plane
// transpose exactly, and every legacy packet encoding must be rejected.
(function () {
  const assert = require('assert');
  const names = ['decodeVectraCoreQuinticPacket108', 'streamPacketBytesToPkt',
                 'base64ToBytes', 'crc32c', 'parseVirPacketBlock', 'decodeStreamedPacketPayloads',
                 'decodeVirPacketBlockPacket', 'decodeVirPacketBlock', 'getVirPacketView'];
  const src = names.map(grab).filter(Boolean).join('\n');
  if (names.some(name => !src.includes('function ' + name + '('))) {
    check('VPB1 helper functions extractable', false);
    return;
  }
  const scope = new Function(src + '; return { ' + names.join(', ') + ' };')();
  const crcInput = Uint8Array.from('123456789', c => c.charCodeAt(0));
  check('CRC32C Castagnoli known vector (123456789 = 0xe3069283)', scope.crc32c(crcInput) === 0xE3069283);

  const rawPackets = [new Uint8Array(108), new Uint8Array(108)];
  for (let i = 0; i < 108; i++) {
    rawPackets[0][i] = (i * 37 + 11) & 0xFF;
    rawPackets[1][i] = (i * 73 + 199) & 0xFF;
  }
  // Distinct arbitrary NaN payloads pin bit preservation through float fields.
  new DataView(rawPackets[0].buffer).setUint32(0, 0x7FC12345, true);
  new DataView(rawPackets[1].buffer).setUint32(24, 0x7FA00001, true);

  function makeBlock(payloads) {
    const block = new Uint8Array(16 + payloads.length * 108);
    block.set([0x56, 0x50, 0x42, 0x31], 0); // VPB1
    const view = new DataView(block.buffer);
    view.setUint32(4, payloads.length, true);
    view.setUint32(8, payloads.length * 108, true);
    for (let byteIndex = 0; byteIndex < 108; byteIndex++) {
      for (let packetIndex = 0; packetIndex < payloads.length; packetIndex++) {
        block[16 + byteIndex * payloads.length + packetIndex] = payloads[packetIndex][byteIndex];
      }
    }
    view.setUint32(12, scope.crc32c(block, 16, block.length), true);
    return block;
  }

  const block = makeBlock(rawPackets);
  const base64 = Buffer.from(block).toString('base64');
  let decoded;
  try { decoded = scope.decodeVirPacketBlock(scope.base64ToBytes(base64)); } catch (_) {}
  check('streamed base64 VPB1 block decodes two packets', !!decoded && decoded.packetCount === 2 && decoded.packets.length === 2);
  check('two arbitrary 108-byte packets roundtrip bit-for-bit (including NaN bits)',
    !!decoded && rawPackets.every((raw, i) => assert.deepStrictEqual(decoded.packets[i], raw) === undefined));

  let packetObjectsDecoded = false;
  try {
    const packets = decoded.packets.map(scope.streamPacketBytesToPkt);
    packetObjectsDecoded = packets.length === 2;
  } catch (_) {}
  check('VPB1 payloads decode through the production packet object path', packetObjectsDecoded);

  const empty = makeBlock([]);
  let emptyDecoded;
  try { emptyDecoded = scope.decodeVirPacketBlock(scope.base64ToBytes(Buffer.from(empty).toString('base64'))); } catch (_) {}
  check('empty VPB1 block roundtrips with zero packets and a 16-byte header',
    !!emptyDecoded && emptyDecoded.packetCount === 0 && emptyDecoded.packets.length === 0 && emptyDecoded.endOffset === 16);

  function expectBlockError(name, candidate, pattern) {
    let message = '';
    try { scope.decodeVirPacketBlock(candidate); } catch (err) { message = err.message; }
    check(name, pattern.test(message));
  }
  expectBlockError('truncated VPB1 header is rejected', block.slice(0, 15), /truncated header/i);
  expectBlockError('truncated VPB1 payload is rejected', block.slice(0, block.length - 1), /truncated byte-plane payload/i);
  const badMagic = block.slice(); badMagic[0] = 0;
  expectBlockError('bad VPB1 magic is rejected', badMagic, /magic/i);
  const badCount = block.slice(); new DataView(badCount.buffer).setUint32(4, 3, true);
  expectBlockError('VPB1 packet count inconsistent with encoded length is rejected', badCount, /length/i);
  const badLength = block.slice(); new DataView(badLength.buffer).setUint32(8, 1, true);
  expectBlockError('wrong VPB1 encoded length is rejected', badLength, /length/i);
  const overflowingCount = block.slice(); new DataView(overflowingCount.buffer).setUint32(4, 0xFFFFFFFF, true);
  expectBlockError('VPB1 count * 108 overflow is rejected before allocation', overflowingCount, /overflow/i);
  const badCrc = block.slice(); badCrc[badCrc.length - 1] ^= 0x80;
  expectBlockError('bad VPB1 payload CRC32C is rejected', badCrc, /CRC32C mismatch/i);
  const trailing = new Uint8Array(block.length + 1); trailing.set(block);
  expectBlockError('trailing bytes after a complete streamed VPB1 block are rejected', trailing, /trailing data/i);
  let badBase64 = false;
  try { scope.base64ToBytes('not base64'); } catch (err) { badBase64 = /invalid base64/i.test(err.message); }
  check('malformed packet base64 is rejected descriptively', badBase64);

  const vpr1Block = block.slice();
  vpr1Block[2] = 0x52; // VPB1 -> VPR1; payload and CRC remain otherwise valid.
  expectBlockError('VPR1 block magic is rejected', vpr1Block, /bad VPB1 magic/i);

  function expectStreamError(name, event, pattern = /unsupported streamed packet encoding/i) {
    let message = '';
    try { scope.decodeStreamedPacketPayloads(event); } catch (err) { message = err.message; }
    check(name, pattern.test(message));
  }
  let streamedPackets = null;
  try { streamedPackets = scope.decodeStreamedPacketPayloads({ packet_encoding: 'vir-plane-v1', packets_b64: base64 }); } catch (_) {}
  check('vir-plane-v1 packets_b64 stream event decodes bit-exactly',
    !!streamedPackets && rawPackets.every((raw, i) => assert.deepStrictEqual(streamedPackets[i], raw) === undefined));
  let streamedEmpty = null;
  try {
    streamedEmpty = scope.decodeStreamedPacketPayloads({
      packet_encoding: 'vir-plane-v1', packets_b64: Buffer.from(empty).toString('base64')
    });
  } catch (_) {}
  check('empty vir-plane-v1 stream event produces an empty packet list', !!streamedEmpty && streamedEmpty.length === 0);
  expectStreamError('legacy streamed hex packets event is rejected', { packets: ['00'] });
  expectStreamError('legacy empty streamed hex packets event is rejected', { packets: [] });
  expectStreamError('vir-plane-rle-v1 stream event is rejected', { packet_encoding: 'vir-plane-rle-v1', packets_b64: base64 });
  expectStreamError('unknown stream packet encoding is rejected', { packet_encoding: 'future-codec', packets_b64: base64 });
  expectStreamError('VPB1 stream event without packets_b64 is rejected',
    { packet_encoding: 'vir-plane-v1' }, /missing packets_b64/i);
  expectStreamError('moves-only legacy preview event is rejected', { moves: [] });

  // Random access reconstructs exactly the original packet payload bytes.
  const descriptor = scope.parseVirPacketBlock(block);
  const compactContext = { packetCodec: 1, packetBlocks: [descriptor], bytes: block, totalPackets: 2 };
  let randomAccessEqual = true;
  for (let i = 0; i < 2; i++) {
    const packetView = scope.getVirPacketView(i, compactContext);
    for (let b = 0; b < 108; b++) randomAccessEqual = randomAccessEqual && packetView.getUint8(b) === rawPackets[i][b];
  }
  check('VPB1 VIRC random-access packet views are bit-identical', randomAccessEqual);
  let rawCodecRejected = false;
  try { scope.getVirPacketView(0, { packetCodec: 0, packetBlocks: [], totalPackets: 1 }); }
  catch (err) { rawCodecRejected = /unsupported VIRC packet codec: 0/i.test(err.message); }
  check('raw codec 0 random-access contexts are rejected', rawCodecRejected);

  // Full VIRC parse: three layers, with an empty layer between two VPB1 blocks.
  const parseSource = grab('parseVirContainer');
  const containerHelpers = ['parseVirPacketBlock', 'decodeVirPacketBlockPacket', 'getVirPacketView']
    .map(grab).filter(Boolean).join('\n');
  if (!parseSource || !containerHelpers.includes('function getVirPacketView(')) {
    check('VIRC parser and VPB1 random-access helpers extractable', false);
    return;
  }
  const nodes = new Map();
  const documentStub = {
    getElementById(id) {
      if (!nodes.has(id)) nodes.set(id, { style: {}, textContent: '' });
      return nodes.get(id);
    }
  };
  const containerScope = new Function(
    'crc32c', 'decodeSplinePacket120', 'decodeVectraCoreQuinticPacket108',
    'decodeVirSegmentPacket128', 'expandSplinePacketToMoves', 'invalidateLayerMeshCache',
    'getLayerMoves', 'synthesizeRgb565Thumbnail', 'document',
    'let virContainerContext = null, parsedLayers = [], allMoves = [], globalBounds = null;\n' +
    containerHelpers + '\n' + parseSource +
    '\nreturn { parseVirContainer, context: () => virContainerContext, layers: () => parsedLayers };'
  )(scope.crc32c, null, null, null, null, () => {}, () => {}, () => {}, documentStub);

  function makeVirc(codec = 1) {
    const first = makeBlock([rawPackets[0]]), second = makeBlock([rawPackets[1]]);
    const packetAreaStart = 24 + 3 * 32;
    const out = new Uint8Array(packetAreaStart + first.length + second.length + 8);
    out.set([0x56, 0x49, 0x52, 0x43], 0); // VIRC
    const view = new DataView(out.buffer);
    view.setUint16(4, 1, true);
    view.setUint16(6, codec, true);
    view.setUint32(8, 3, true);
    view.setUint32(12, 2, true);
    const entries = [
      { first: 0, count: 1, zNm: 200000, timeUs: 1000000 },
      { first: 1, count: 0, zNm: 400000, timeUs: 2000000 },
      { first: 1, count: 1, zNm: 600000, timeUs: 3000000 }
    ];
    entries.forEach((entry, i) => {
      const at = 24 + i * 32;
      view.setUint32(at, i, true);
      view.setUint32(at + 4, entry.first, true);
      view.setUint32(at + 8, entry.count, true);
      view.setUint32(at + 16, entry.zNm, true);
      view.setUint32(at + 24, entry.timeUs, true);
    });
    out.set(first, packetAreaStart);
    out.set(second, packetAreaStart + first.length);
    view.setUint32(16, scope.crc32c(out, 0, 16), true);
    out.set([0x56, 0x45, 0x4E, 0x44], out.length - 8); // VEND
    view.setUint32(out.length - 4, scope.crc32c(out, 0, out.length - 4), true);
    return { bytes: out, packetAreaStart };
  }

  const validVirc = makeVirc();
  let parsedVirc = null;
  try { parsedVirc = containerScope.parseVirContainer(validVirc.bytes.buffer); } catch (_) {}
  const parsedContext = containerScope.context();
  check('codec 1 VIRC parses and retains its empty middle layer',
    !!parsedVirc && parsedVirc.layersCount === 3 && containerScope.layers()[1].packetCount === 0 &&
    containerScope.layers()[1].moves === null && parsedContext.packetBlocks.length === 2);
  let containerRandomAccess = !!parsedContext;
  if (parsedContext) {
    for (let i = 0; i < 2; i++) {
      const packetView = scope.getVirPacketView(i, parsedContext);
      for (let b = 0; b < 108; b++) containerRandomAccess = containerRandomAccess && packetView.getUint8(b) === rawPackets[i][b];
    }
  }
  check('parsed VIRC random access skips the empty layer and stays bit-exact', containerRandomAccess);

  function expectVircCodecError(name, codec) {
    const candidate = makeVirc(codec).bytes;
    let message = '';
    try { containerScope.parseVirContainer(candidate.buffer); } catch (err) { message = err.message; }
    check(name, new RegExp('Unsupported VIRC packet codec: ' + codec, 'i').test(message));
  }
  expectVircCodecError('raw VIRC codec 0 is rejected', 0);
  expectVircCodecError('VPR1 VIRC codec 2 is rejected', 2);
  expectVircCodecError('unknown VIRC codec is rejected', 9);

  function expectVircError(name, candidate, pattern) {
    let message = '';
    try { containerScope.parseVirContainer(candidate.buffer); } catch (err) { message = err.message; }
    check(name, pattern.test(message));
  }
  const badHeaderCrc = makeVirc().bytes;
  badHeaderCrc[16] ^= 0x80;
  expectVircError('VIRC header CRC32C corruption is rejected', badHeaderCrc, /header CRC32C mismatch/i);
  const badFooterMagic = makeVirc().bytes;
  badFooterMagic[badFooterMagic.length - 8] ^= 0x80;
  expectVircError('VIRC footer magic corruption is rejected', badFooterMagic, /footer magic mismatch/i);
  const badFooterCrc = makeVirc().bytes;
  badFooterCrc[badFooterCrc.length - 1] ^= 0x80;
  expectVircError('VIRC container CRC32C corruption is rejected', badFooterCrc, /footer CRC32C mismatch/i);
  const truncatedVirc = makeVirc().bytes.slice(0, -1);
  expectVircError('truncated VIRC footer is rejected', truncatedVirc, /footer magic mismatch/i);
  const badVersion = makeVirc().bytes;
  new DataView(badVersion.buffer).setUint16(4, 2, true);
  expectVircError('unsupported VIRC version is rejected', badVersion, /unsupported VIRC version: 2/i);

  // This is the former 32-byte VIRC + 120-byte raw-packet layout. Codec 0 is
  // deliberately valid for that legacy parser, so this pins removal of its bypass.
  const legacy32 = new Uint8Array(32 + 20 + 120 + 8);
  legacy32.set([0x56, 0x49, 0x52, 0x43], 0);
  const legacyView = new DataView(legacy32.buffer);
  legacyView.setUint16(4, 1, true);
  legacyView.setUint16(6, 0, true);
  legacyView.setUint32(8, 1, true);
  legacyView.setUint32(12, 1, true);
  legacyView.setUint32(16, 32, true);
  legacyView.setUint32(24, 52, true);
  legacyView.setUint32(40, 52, true);
  legacyView.setUint32(44, 1, true);
  expectVircError('legacy 32-byte VIRC raw-packet layout is rejected', legacy32, /unsupported VIRC packet codec: 0/i);
  check('legacy 32-byte VIRC parser branch is removed', !/is32ByteHeader|idxOffsetLow|payloadOffsetLow/.test(js));

  const vpr1Virc = makeVirc().bytes;
  vpr1Virc[validVirc.packetAreaStart + 2] = 0x52;
  new DataView(vpr1Virc.buffer).setUint32(
    vpr1Virc.length - 4, scope.crc32c(vpr1Virc, 0, vpr1Virc.length - 4), true
  );
  expectVircError('codec 1 VIRC rejects VPR1 packet blocks', vpr1Virc, /bad VPB1 magic/i);
})();

check('main.js updates #hud-file-name-pill alongside #hud-file-name',
  /beginLiveSlice[\s\S]*hud-file-name-pill[\s\S]*sliceAndLoad[\s\S]*hud-file-name-pill/.test(js));

// Slicing badge: exactly two lines ("slicing" / model name)
const sbt = grab('sliceBadgeText');
check('sliceBadgeText exists and returns "slicing\\n<name without .stl>"',
  !!sbt && sbt('benchy.stl') === 'slicing\nbenchy' && sbt('My Model.STL') === 'slicing\nMy Model');
check('sliceBadgeText strips (server default) suffix cleanly',
  !!sbt && sbt('benchy.stl (server default)') === 'slicing\nbenchy' &&
  sbt('My Custom Model.stl (server default)') === 'slicing\nMy Custom Model');
check('slicing badge used during streaming (no long progress string in badge)',
  /showLoading\(sliceBadgeText\(name\)\)/.test(js));

// Long-name truncation: gradient mask fade, NO ellipsis
check('gradient mask fade on TEXT elements only (never the outer badge widget)',
  /mask-image:\s*linear-gradient\(to right, #000 78%, transparent 98%\)/.test(html) &&
  /#hud-file-name, #hud-file-name-pill, #paf-text \{/.test(html) &&
  !/mask-image[\s\S]{0,200}#playback-active-feature/.test(html) && !/#playback-active-feature[^}]*mask-image/.test(html));
check('#paf-text is inline-block so the mask clips text, not the widget',
  /#paf-text \{[\s\S]*?display: inline-block;/.test(html));
check('no text-overflow:ellipsis left on those elements',
  !/text-overflow:\s*ellipsis/.test(html));

// Fixed dimensions for playback active feature & controls to eliminate layout jank
check('#playback-active-feature has fixed width and flex-shrink: 0',
  /#playback-active-feature \{[\s\S]*?width:\s*(158|184)px;[\s\S]*?min-width:\s*(158|184)px;[\s\S]*?max-width:\s*(158|184)px;[\s\S]*?flex-shrink:\s*0;/.test(html));
check('#paf-text has fixed 18ch/21ch width and tabular-nums',
  /#paf-text \{[\s\S]*?width:\s*(18|21)ch;[\s\S]*?min-width:\s*(18|21)ch;[\s\S]*?max-width:\s*(18|21)ch;[\s\S]*?font-variant-numeric:\s*tabular-nums;/.test(html));
check('#btn-speed-toggle has fixed 44px width',
  /id="btn-speed-toggle"[\s\S]*?width:44px;\s*min-width:44px;\s*max-width:44px;/.test(html));

// Playback Loop button & accelerated volumetric rendering (CLAIM-234)
check('index.html has #btn-loop-toggle in playback-bar',
  /<div id="playback-bar"[\s\S]*?id="btn-loop-toggle"[\s\S]*?<\/div>/.test(html));
check('#btn-loop-toggle has class playback-btn and aria-label',
  /id="btn-loop-toggle"[^>]*class="playback-btn"[^>]*aria-label="Loop Playback"/.test(html) ||
  /class="playback-btn"[^>]*id="btn-loop-toggle"[^>]*aria-label="Loop Playback"/.test(html));
check('Playback controller defines isLooping and toggleLoop',
  /const Playback = \{[\s\S]*?isLooping:\s*false[\s\S]*?toggleLoop\(\)/.test(js));
check('Playback.toggleLoop toggles isLooping and updates aria-pressed and active class',
  /toggleLoop\(\)\s*\{[\s\S]*?this\.isLooping\s*=\s*!this\.isLooping[\s\S]*?classList\.toggle\('active',\s*this\.isLooping\)[\s\S]*?setAttribute\('aria-pressed',\s*this\.isLooping\s*\?\s*'true'\s*:\s*'false'\)/.test(js));

(function () {
  const playbackMatch = js.match(/const Playback = \{[\s\S]*?\n\};/);
  if (playbackMatch) {
    let mockAria = null;
    let mockClass = null;
    const mockDoc = {
      getElementById(id) {
        if (id === 'btn-loop-toggle') {
          return {
            classList: {
              toggle(cls, val) { mockClass = val ? cls : null; }
            },
            setAttribute(name, val) {
              if (name === 'aria-pressed') mockAria = val;
            }
          };
        }
        return null;
      }
    };
    const fn = new Function('document', 'Telemetry', 'requestRender', playbackMatch[0] + '; return Playback;');
    const pb = fn(mockDoc, { log() {} }, () => {});
    check('Playback initial isLooping is false', pb.isLooping === false);
    pb.toggleLoop();
    check('Playback.toggleLoop sets isLooping true, aria-pressed true, active class',
      pb.isLooping === true && mockAria === 'true' && mockClass === 'active');
    pb.toggleLoop();
    check('Playback.toggleLoop sets isLooping false, aria-pressed false',
      pb.isLooping === false && mockAria === 'false' && mockClass === null);
  } else {
    check('Playback controller extracted', false);
  }
})();

check('buildLayerVolumetricMesh accepts subdivide parameter and returns isSubdivided flag',
  /function buildLayerVolumetricMesh\([^)]*subdivide\s*=\s*false\)[\s\S]*isSubdivided:\s*Boolean\(subdivide\)/.test(js));
check('buildToolpathMeshes passes wantSubdiv based on layer 0 or intra ratio / playback',
  /const wantSubdiv\s*=\s*\(l\s*===\s*0\)\s*\|\|\s*\(l\s*===\s*maxLayerIdx\s*&&\s*\(intraLayerRatio\s*<\s*0\.999\s*\|\|\s*Playback\.isPlaying\)\)/.test(js));
check('applyLayerProgress on-demand rebuilds non-subdivided layer when scrubbing or playing',
  /applyLayerProgress\(curLayer,\s*intraRatio\)[\s\S]*wantSubdiv[\s\S]*!cachedLayerMeshes\[curLayer\]\.isSubdivided[\s\S]*buildLayerEntry\(curLayer,[\s\S]*true\)/.test(js)
  // The dispatcher routes to the volumetric builder (tube off) or the tube
  // builder (tube on, falls back to ribbon) — either way the rebuild happens.
  && /function buildLayerEntry\([^)]*\)[\s\S]*buildLayerVolumetricMesh\(layerIdx,/.test(js));
check('updatePeakSpeedHUD samples packets with step = totalP / 4000',
  /updatePeakSpeedHUD\(\)[\s\S]*Math\.max\(1,\s*Math\.floor\(totalP\s*\/\s*4000\)\)/.test(js));

// Slice failure badge: red dot (not green) + fits small phones
check('showSliceError sets __statusError and paints #paf-dot red',
  /function showSliceError[\s\S]*?__statusError[\s\S]*?paf-dot[\s\S]*?#ff5555/.test(js));
check('sliceAndLoad failure path calls showSliceError (no bare hideLoading restore)',
  /catch \(err\) \{[\s\S]*?showSliceError\(err\.message\)/.test(js));
check('badge repaint holds red while __statusError is set',
  /if \(!window\.__statusError\)[\s\S]*?pafDot\.style\.background/.test(js));
check('benchmark slice failure also holds the red badge',
  /showSliceError\(err\.message\);[\s\S]*?benchmark slice failed/.test(js));
check('next slice attempt clears the stale error badge (prepareForSlice)',
  /function prepareForSlice[\s\S]*?__statusError = null/.test(js));
check('small-phone media query shrinks the badge so the bar fits 390px',
  /@media \(max-width: 480px\)[\s\S]*?#playback-active-feature[\s\S]*?width:\s*128px;/.test(html));

if (failures) { console.error(failures + ' check(s) failed'); process.exit(1); }
console.log('PASS: viewer streams production packets live (no reload), benchy default kept, layer estimate exact');
