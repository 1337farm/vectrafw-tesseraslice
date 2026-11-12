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
check('during slicing the top bound never exceeds the current generated layer (slider.max = li per event)',
  /function addStreamedLayer[\s\S]*slider\.max = String\(li\)/.test(js));
check('thumb follows latest layer ONLY when no manual hold (gated auto-follow)',
  /function addStreamedLayer[\s\S]*if \(!manualLayerHold\) \{\s*slider\.value = String\(li\);/.test(js) &&
  /function addStreamedLayer[\s\S]*vSlider\.max = String\(li\);/.test(js));
check('numeric readout uses held value (clamped to streamed range), not stream tip',
  /function addStreamedLayer[\s\S]*const held = Math\.max\(0, Math\.min\(parseInt\(slider\.value\) \|\| 0, li\)\)[\s\S]*textContent = String\(held\)/.test(js));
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

check('main.js has beginLiveSlice + addStreamedLayer + streamRoleKey (live render path)',
  /function beginLiveSlice\(/.test(js) && /function addStreamedLayer\(/.test(js) && /function streamRoleKey\(/.test(js));
check('beginLiveSlice pre-allocates parsedLayers to the exact total layer count',
  /function beginLiveSlice[\s\S]*new Array\(totalLayers\)/.test(js));
check('addStreamedLayer renders immediately via buildToolpathMeshes on the held (clamped) layer',
  /function addStreamedLayer[\s\S]*buildToolpathMeshes\(held, 1\.0\)/.test(js));
check('progress stream feeds layer events into addStreamedLayer',
  /streamSliceProgress[\s\S]*addStreamedLayer\(ev\)/.test(js));
check('streamed production packets: hexToBytes + streamPacketToPkt via decodeVectraCoreQuinticPacket108',
  /function hexToBytes\(/.test(js) && /function streamPacketToPkt\(/.test(js) &&
  /streamPacketToPkt[\s\S]*decodeVectraCoreQuinticPacket108/.test(js));
check('addStreamedLayer expands ev.packets with expandSplinePacketToMoves (same as .vir parse)',
  /function addStreamedLayer[\s\S]*ev\.packets[\s\S]*expandSplinePacketToMoves\(/.test(js));
check('legacy chord fallback (ev.moves) still present', /ev\.moves \|\| \[\]/.test(js));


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

const streamRoleKey = grab('streamRoleKey');
if (streamRoleKey) {
  const cases = [[0, 0, 'travel'], [0, 1, 'travel'], [1, 1, 'outerWall'], [2, 1, 'innerWall'],
                 [3, 1, 'solidSkin'], [4, 1, 'infill'], [5, 1, 'bridge'], [6, 1, 'support'],
                 [7, 1, 'overhang'], [10, 1, 'support'], [11, 1, 'outerWall'], [12, 1, 'innerWall']];
  check('streamRoleKey maps vir role codes (0 travel, 1-7, 10-12)',
    cases.every(([c, e, want]) => streamRoleKey(c, e) === want));
} else {
  check('streamRoleKey extractable', false);
}

// Functional: a synthetic production packet (hex of the 108-byte .vir payload)
// must decode and expand identically through the stream path.
(function () {
  const names = ['hornerQuintic', 'mapRoleFromPacket', 'expandSplinePacketToMoves',
                 'decodeVectraCoreQuinticPacket108', 'hexToBytes', 'streamPacketToPkt'];
  const src = names.map(grab).filter(Boolean).join('\n');
  if (!src.includes('streamPacketToPkt')) { check('packet fns extractable', false); return; }
  const scope = new Function(src + '; return { streamPacketToPkt, expandSplinePacketToMoves };')();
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
  const hex = Array.from(buf).map(b => b.toString(16).padStart(2, '0')).join('');
  const pkt = scope.streamPacketToPkt(hex);
  const moves = scope.expandSplinePacketToMoves(pkt, 0, 100);
  const last = moves[moves.length - 1];
  check('streamed packet decodes (108B payload) and expands to moves', moves.length >= 1);
  check('expanded move ends at p(1) = (15, 20, 0.2)', Math.abs(last.x2 - 15) < 1e-4 && Math.abs(last.y2 - 20) < 1e-4 && Math.abs(last.z2 - 0.2) < 1e-4);
  check('expanded move is extrusion outerWall', last.isExtrude === true && last.role === 'outerWall');
  check('expanded move preserves ffFlags and roleCode', last.ffFlags === 0 && last.roleCode === 1);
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
  /applyLayerProgress\(curLayer,\s*intraRatio\)[\s\S]*wantSubdiv[\s\S]*!cachedLayerMeshes\[curLayer\]\.isSubdivided[\s\S]*buildLayerVolumetricMesh\(curLayer,[\s\S]*true\)/.test(js));
check('updatePeakSpeedHUD samples packets with step = totalP / 4000',
  /updatePeakSpeedHUD\(\)[\s\S]*Math\.max\(1,\s*Math\.floor\(totalP\s*\/\s*4000\)\)/.test(js));

if (failures) { console.error(failures + ' check(s) failed'); process.exit(1); }
console.log('PASS: viewer streams production packets live (no reload), benchy default kept, layer estimate exact');
