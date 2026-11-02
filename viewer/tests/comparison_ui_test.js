#!/usr/bin/env node
/**
 * Static wiring tests for the comparison / diff view and topbar overflow fix
 * in viewer/index.html. Plain node, zero deps — reads the HTML and asserts the
 * required hooks exist and known scaffolding bugs are gone.
 *
 * Run: node viewer/tests/comparison_ui_test.js
 */
'use strict';

const fs = require('fs');
const path = require('path');

const html = fs.readFileSync(path.join(__dirname, '..', 'index.html'), 'utf8');
const beadSrc = fs.readFileSync(path.join(__dirname, '..', 'bead_material.js'), 'utf8');
const BM = require(path.join(__dirname, '..', 'bead_material.js'));

let failures = 0;
function check(cond, label, detail) {
  if (cond) {
    console.log('  ok   ' + label);
  } else {
    failures++;
    console.error('  FAIL ' + label + (detail !== undefined ? '  (' + detail + ')' : ''));
  }
}

// --- Comparison / diff UI elements exist ---
check(/id="btn-vp-diff"/.test(html), 'btn-vp-diff button exists in viewport-height-tabs');
check(/id="btn-comparison-mode"/.test(html), 'btn-comparison-mode toggle exists');
check(/id="webgl-canvas-secondary"/.test(html), 'secondary canvas exists');
check(/id="viewport-secondary"/.test(html), 'secondary pane exists');
check(/id="btn-sync-views"/.test(html), 'btn-sync-views exists');
check(/id="btn-load-reference"/.test(html), 'btn-load-reference exists');
check(/id="btn-swap-compare"/.test(html), 'btn-swap-compare exists (diff swap)');
check(/id="btn-contrast-diff"/.test(html), 'btn-contrast-diff exists (diff contrast)');

// --- Comparison logic functions wired ---
check(/function setComparisonMode\(/.test(html), 'setComparisonMode() defined');
check(/function initSecondaryRenderer\(/.test(html), 'initSecondaryRenderer() defined (lazy renderer2)');
check(/function syncCameraToReference\(/.test(html), 'syncCameraToReference() defined');
check(/function syncReferenceLayers\(/.test(html), 'syncReferenceLayers() defined (layer sync)');
check(/function updateDiffOverlay\(/.test(html), 'updateDiffOverlay() defined (vp-diff overlap)');
check(/function parseReferenceBuffer\(/.test(html), 'parseReferenceBuffer() defined (.vir/.gcode reference)');
check(/btnComparisonMode\.addEventListener\('click'/.test(html), 'btn-comparison-mode click handler wired');
check(/btnSyncViews\.addEventListener\('click'/.test(html), 'btn-sync-views click handler wired');
check(/btnLoadReference\.addEventListener\('click'/.test(html), 'btn-load-reference click handler wired');
check(/btnVpDiff\.addEventListener\('click'/.test(html), 'btn-vp-diff click handler wired');
check(/refRenderer\.render\(refScene, refCamera\)/.test(html), 'animate loop renders secondary renderer');

// --- Diff mode CSS + class handling ---
check(/#viewport-container\.vp-diff/.test(html), 'vp-diff CSS exists');
check(/\.diff-only/.test(html) && /#viewport-container\.vp-diff \.diff-only/.test(html), 'diff-only controls shown only in diff mode');
check(/vp-diff-active/.test(html), 'vp-diff-active body class handled');
check(/setViewportHeightMode\('diff'\)/.test(html) || /mode === 'diff'/.test(html), "setViewportHeightMode handles 'diff'");

// --- Scaffolding bugfixes (A3) ---
check(/const fullLabel = btnFull\.querySelector\('\.vp-label'\);/.test(html), 'fullLabel declared in setViewportHeightMode (no ReferenceError)');
// the scaffolding bug was the SAME documentElement.classList.remove line twice in a row;
// legitimate single removals exist in several branches, so assert no consecutive duplicates
check(!/document\.documentElement\.classList\.remove\('vp-fullscreen-active'\);\s*\n\s*document\.documentElement\.classList\.remove\('vp-fullscreen-active'\);/.test(html), 'no consecutive duplicated vp-fullscreen-active removal lines');
// TDZ guard: comparison state must be declared before animate()/updateViewportSize() run
const declIdx = html.indexOf('let comparisonActive = false;');
const animateIdx = html.indexOf('function animate(');
check(declIdx > 0 && animateIdx > 0 && declIdx < animateIdx, 'comparison state declared before animate() (no TDZ ReferenceError)', `decl@${declIdx} animate@${animateIdx}`);

// --- Topbar overflow fix (BROKEN-003) ---
check(/id="topbar-controls"/.test(html), 'topbar-controls wrapper exists');
check(/id="btn-topbar-more"/.test(html) && /id="topbar-more-menu"/.test(html), 'overflow ⋯ menu button + panel exist');
check(/function layoutTopbar\(\)/.test(html), 'layoutTopbar() defined');
check(/lastTopbarWidth/.test(html) && /if \(w === lastTopbarWidth\) return;/.test(html), 'layoutTopbar guarded against ResizeObserver feedback loop (width-change guard)');
check(/#viewport-topbar\s*\{[^}]*overflow-x:\s*auto/s.test(html) === false && /#topbar-controls\s*\{[^}]*overflow-x:\s*auto/s.test(html), 'overflow scroll is on #topbar-controls, not #viewport-topbar (menu not clipped)');
check(/<\/div>\s*\n\s*<!-- NOTE: the menu must NOT live inside/.test(html) || /id="topbar-more-menu"><\/div>\s*\n\s*<\/div>/.test(html), 'topbar-more-menu is a child of #viewport-topbar, not of the overflow container');
check(/#topbar-controls\s*\{[^}]*overflow-x:\s*auto/s.test(html), 'topbar-controls scrolls horizontally (never off-page)');
check(/ResizeObserver[\s\S]{0,200}layoutTopbar/.test(html) || /layoutTopbar\(\)/.test(html), 'layoutTopbar hooked to resize');

// --- Base layout sanity for comparison split ---
check(/#viewport-container\s*\{[^}]*flex-direction:\s*column/s.test(html), 'viewport-container base direction is column');
check(/#viewport-container\.comparison-mode\s*\{[^}]*flex-direction:\s*row/s.test(html), 'comparison-mode switches to row');

// --- Mobile / overlap layout rules (BROKEN: pane topbar overlapped shared topbar, buttons unclickable) ---
check(/\.viewport-pane \.viewport-topbar\s*\{[^}]*display:\s*none/s.test(html), 'pane topbar hidden by default (no overlap with shared topbar)');
check(/#viewport-container\.comparison-mode \.viewport-pane \.viewport-topbar\s*\{[^}]*display:\s*flex[^}]*top:\s*52px/s.test(html), 'pane topbar shown in comparison mode, stacked below shared topbar (top:52px)');
check(/\.viewport-pane \.viewport-topbar \.viewport-toggle\s*\{[^}]*pointer-events:\s*auto/s.test(html), 'pane topbar buttons are clickable (pointer-events:auto)');
check(/@media \(max-width: 540px\)[\s\S]*?\.viewport-toggle \.vp-label,\s*\n\s*\.comparison-toggle \.vp-label\s*\{\s*display:\s*none/s.test(html), 'mobile: topbar button labels icon-only at <=540px');
check(/@media \(max-width: 840px\)[\s\S]*?#viewport-container\.comparison-mode \{\s*flex-direction:\s*column/s.test(html), 'mobile: comparison panes stack vertically at <=840px');

// ===========================================================================
// Step-2 viewer fixes (RENDERING_TRIAGE §2-5): bead shader, roleMap, ;Z:,
// ref colors, diff re-parenting, camera-sync gating, Z-based layer sync.
// ===========================================================================

// --- Bead shader: uniform-table-free, junction-frame normals (v4) ---
// v4 deleted the profileNormals[] table entirely: per-vertex `pn` carries
// the profile normal and `iNrm` carries the junction frame, so there is
// nothing left to index dynamically. The v3 if-chain is gone with the table.
check(!/profileNormals\s*\[/.test(beadSrc), 'bead_material.js: no profileNormals table left (source)');
check(!/profileOffsets\[/.test(beadSrc) && !/profileCounts\[/.test(beadSrc) && !/profileVertices\[/.test(beadSrc),
  'bead_material.js: profileOffsets[/profileCounts[/profileVertices[ uniform indexing fully removed');
check(!/_bn2/.test(beadSrc), 'bead_material.js: _bn2 station-mix variable gone (was the lighting bug)');
check(/'vectra-bead-v4'/.test(beadSrc) && !/'vectra-bead-v3'/.test(beadSrc), "customProgramCacheKey bumped to 'vectra-bead-v4'");
check(/<script src="bead_material\.js\?v=4"><\/script>/.test(html), 'index.html cache-busts bead_material.js?v=4');

// --- Bead shader: inspect the ACTUAL generated vertex shader via onBeforeCompile ---
{
  const fakeTHREE = { DoubleSide: 2, MeshStandardMaterial: function (o) { this.opts = o; } };
  const mat = BM.createMaterial(fakeTHREE);
  const shader = { uniforms: {}, vertexShader: ['#include <common>', '#include <beginnormal_vertex>', '#include <begin_vertex>'].join('\n') };
  mat.onBeforeCompile(shader);
  const vs = shader.vertexShader;
  check((vs.match(/profileNormals\s*\[/g) || []).length === 0,
    'generated vertex shader: no profileNormals table at all');
  check(Object.keys(shader.uniforms).length === 0, 'no uniforms uploaded (per-vertex pn + iNrm carry everything)', Object.keys(shader.uniforms).join(',') || '(none)');
  check(!/int _prof/.test(vs) && !/_bn2/.test(vs),
    'generated vertex shader: no profile-select chain (nothing left to select)');
  check(/vec3 objectNormal = normalize\(vec3\(_bn\.x \* _bpn\.x, _bn\.y \* _bpn\.x, _bpn\.y\)\)/.test(vs),
    'generated vertex shader: surface normal aims the profile with the junction frame (_bn), not station mix');
  check(mat.customProgramCacheKey() === 'vectra-bead-v4', "material.customProgramCacheKey() === 'vectra-bead-v4'", mat.customProgramCacheKey());

  // Numeric pin: the shader normal equals junction-frame x profile-normal.
  // +X segment, start ring: _bn=(0,1) from iNrm; vertex at profile top (pn=(0,1)).
  const bn = [0, 1], bpn = [0, 1];
  const ox = bn[0] * bpn[0], oy = bn[1] * bpn[0], oz = bpn[1];
  const l = Math.hypot(ox, oy, oz);
  check(Math.abs(ox / l) < 1e-9 && Math.abs(oy / l) < 1e-9 && Math.abs(oz / l - 1) < 1e-9,
    'normal pin: crown of a +X bead points straight up (0,0,1)');
}

// --- roleMap: new targets, verified against the viewer role list ---
{
  const rmMatch = html.match(/const roleMap = \(t\) => \{[\s\S]*?\n  \};/);
  check(!!rmMatch, 'roleMap extracted from parseGcodeReference');
  const roleMap = eval('(' + rmMatch[0].replace(/^const roleMap = /, '').replace(/;\s*$/, '') + ')');
  check(roleMap('Overhang perimeter') === 'overhang', "roleMap('Overhang perimeter') → 'overhang'", roleMap('Overhang perimeter'));
  check(roleMap('Perimeter') === 'innerWall', "roleMap('Perimeter') → 'innerWall' (plain perimeter = inner wall)", roleMap('Perimeter'));
  check(roleMap('External perimeter') === 'outerWall', "roleMap('External perimeter') → 'outerWall'", roleMap('External perimeter'));
  check(roleMap('Outer wall') === 'outerWall', "roleMap('Outer wall') → 'outerWall'", roleMap('Outer wall'));
  check(roleMap('Inner perimeter') === 'innerWall', "roleMap('Inner perimeter') → 'innerWall'", roleMap('Inner perimeter'));
  check(roleMap('Solid infill') === 'solidSkin', "roleMap('Solid infill') → 'solidSkin'", roleMap('Solid infill'));
  check(roleMap('Bridge') === 'bridge', "roleMap('Bridge') → 'bridge'", roleMap('Bridge'));
  check(roleMap('Support') === 'support', "roleMap('Support') → 'support'", roleMap('Support'));
  check(roleMap('Skirt') === 'skirt', "roleMap('Skirt') → 'skirt'", roleMap('Skirt'));
  check(roleMap('Sparse infill') === 'infill', "roleMap('Sparse infill') → 'infill'", roleMap('Sparse infill'));
  // every roleMap output must be a key of the viewer role list (ROLE_NAMES/ROLE_COLORS)
  const rnMatch = html.match(/const ROLE_NAMES = \{([\s\S]*?)\};/);
  const roleKeys = rnMatch ? [...rnMatch[1].matchAll(/^\s*([A-Za-z]+):/gm)].map(m => m[1]) : [];
  check(roleKeys.length >= 10, 'ROLE_NAMES role list extracted', roleKeys.join(','));
  const samples = ['Overhang perimeter', 'Perimeter', 'External perimeter', 'Inner perimeter', 'Solid infill', 'Top/Bottom solid', 'Bridge', 'Support', 'Skirt', 'Brim', 'Sparse infill', 'Gap fill'];
  check(samples.every(s => roleKeys.includes(roleMap(s))), 'all roleMap outputs are viewer role keys (ROLE_NAMES)', samples.map(s => roleMap(s)).join(','));
  const rcMatch = html.match(/const ROLE_COLORS = \{([\s\S]*?)\};/);
  const colorKeys = rcMatch ? [...rcMatch[1].matchAll(/^\s*([A-Za-z]+):/gm)].map(m => m[1]) : [];
  check(samples.every(s => colorKeys.includes(roleMap(s))), 'all roleMap outputs have ROLE_COLORS entries (per-role ref colors resolvable)', samples.map(s => roleMap(s)).join(','));
}

// --- parseGcodeReference: standalone ";Z:" lines + role mapping, executed for real ---
{
  const pgMatch = html.match(/function parseGcodeReference\(arrayBuffer\) \{[\s\S]*?\n\}/);
  check(!!pgMatch, 'parseGcodeReference extracted from index.html');
  const parseGcodeReference = new Function('TextDecoder', pgMatch[0] + '\nreturn parseGcodeReference;')(TextDecoder);
  const gcode = [
    'G92 E0',
    ';LAYER_CHANGE',
    ';Z:0.2',
    ';TYPE:External perimeter',
    'G1 X10 Y10 F1500 E1',
    'G1 X20 Y10 E2',
    ';LAYER_CHANGE',
    ';Z:0.45',
    ';TYPE:Perimeter',
    'G1 X20 Y20 E3',
    ';LAYER_CHANGE',
    ';Z:0.7',
    ';TYPE:Overhang perimeter',
    'G1 X30 Y20 E4',
    ';TYPE:Sparse infill',
    'G1 X30 Y30 E5',
  ].join('\n');
  const layers = parseGcodeReference(new TextEncoder().encode(gcode).buffer);
  check(layers.length === 3, 'standalone ;Z: parsing: 3 layers detected', `got ${layers.length}`);
  check(layers.map(l => l.z).join(',') === '0.2,0.45,0.7', 'standalone ;Z: sets real layer Z (not cur.z + layerH guess)', layers.map(l => l.z).join(','));
  check(layers[0].moves[0].role === 'outerWall', 'parsed move role: External perimeter → outerWall', layers[0].moves[0].role);
  check(layers[1].moves[0].role === 'innerWall', 'parsed move role: plain Perimeter → innerWall', layers[1].moves[0].role);
  check(layers[2].moves[0].role === 'overhang', 'parsed move role: Overhang perimeter → overhang', layers[2].moves[0].role);
  check(layers[2].moves[1].role === 'infill', 'parsed move role: Sparse infill → infill', layers[2].moves[1].role);
  check(Math.abs(layers[1].moves[0].z1 - 0.45) < 1e-9, 'moves on the ;Z:0.45 layer carry z=0.45', layers[1].moves[0].z1);
}

// --- buildRefLayerMesh: per-role colors ---
{
  const brm = html.match(/function buildRefLayerMesh\(l\) \{[\s\S]*?\n\}/);
  check(!!brm && /ROLE_COLORS\[m\.role\]/.test(brm[0]), 'buildRefLayerMesh colors moves per role via ROLE_COLORS[m.role]');
  check(!!brm && /diffSwap \? REF_ACCENT/.test(brm[0]) && /REF_WIRE/.test(brm[0]), 'buildRefLayerMesh keeps swap-accent and contrast-wire overrides');
}

// --- updateDiffOverlay: re-parent refToolpathGroup into refScene on exit ---
{
  const udo = html.match(/function updateDiffOverlay\(\) \{[\s\S]*?\n\}/);
  check(!!udo, 'updateDiffOverlay extracted');
  check(/scene\.remove\(refToolpathGroup\)/.test(udo[0]) && /refScene\.add\(refToolpathGroup\)/.test(udo[0]),
    'updateDiffOverlay re-adds refToolpathGroup to refScene when leaving diff mode');
}

// --- syncCameraToReference: primary-moved gating + diffSwap in key ---
{
  check(/let lastPrimaryCamKey = '';/.test(html), 'lastPrimaryCamKey declared');
  const scr = html.match(/function syncCameraToReference\(force\) \{[\s\S]*?\n\}/);
  check(!!scr, 'syncCameraToReference(force) extracted');
  check(/if \(!force && key === lastPrimaryCamKey\) return;/.test(scr[0]), 'sync skipped when primary camera pose unchanged');
  check(/camera\.position\.x/.test(scr[0]) && /camera\.quaternion\.w/.test(scr[0]) && /controls\.target/.test(scr[0]),
    'sync key tracks primary position + quaternion + target');
  check(/diffSwap \? 1 : 0/.test(scr[0]), 'sync key includes diffSwap');
}

// --- Z-based layer sync ---
{
  check(/function nearestRefLayerByZ\(z\) \{/.test(html), 'nearestRefLayerByZ(z) defined');
  const srl = html.match(/function syncReferenceLayers\(force\) \{[\s\S]*?\n\}/);
  check(!!srl, 'syncReferenceLayers extracted');
  check(/nearestRefLayerByZ\(pMinZ\)/.test(srl[0]) && /nearestRefLayerByZ\(pMaxZ\)/.test(srl[0]),
    'syncReferenceLayers maps primary range to reference layers by nearest Z');
  check(/parsedLayers\[curMin\]/.test(srl[0]) && /parsedLayers\[curMax\]/.test(srl[0]), 'primary layer z read from parsedLayers[curMin/curMax].z');
  const keyLine = srl[0].match(/const key = `([^`]*)`;/);
  check(!!keyLine && keyLine[1].includes('${pMinZ}') && keyLine[1].includes('${pMaxZ}') && keyLine[1].includes('${diffSwap}'),
    'layer-sync key includes primary layer z values and diffSwap', keyLine && keyLine[1]);

  // Functional: run the real syncReferenceLayers under a stubbed DOM.
  // Primary layers z=[0.2, 0.61] (slider 0..1 at 1); reference z=[0.2,0.4,0.6,0.8].
  // Z mapping must select ref layers 0..2 (nearest to 0.2 and 0.61); the old
  // index-fraction mapping would have selected 0..3.
  const fnSrc = srl[0] + '\n' + html.match(/function nearestRefLayerByZ\(z\) \{[\s\S]*?\n\}/)[0];
  const sandbox = new Function(
    'comparisonActive', 'refLoaded', 'refToolpathGroup', 'document', 'parsedLayers', 'refLayers',
    'refMeshes', 'lastRefSyncKey', 'diffContrast', 'diffSwap', 'refName', 'requestRender', 'buildRefLayerMesh',
    fnSrc + '\nreturn { syncReferenceLayers, nearestRefLayerByZ };'
  );
  const refLs = [0.2, 0.4, 0.6, 0.8].map(z => ({ z, moves: [{}] }));
  const primLs = [{ z: 0.2 }, { z: 0.61 }];
  const doc = {
    getElementById: (id) => id === 'layer-slider' ? { max: '1', value: '1' }
      : id === 'layer-min-slider' ? { value: '0' } : { value: '1000' },
    querySelector: () => null,
  };
  const group = { add() {} };
  const meshes = [];
  const api = sandbox(true, true, group, doc, primLs, refLs, meshes, '', false, false, 'ref.gcode', () => {}, () => ({ visible: false }));
  check(api.nearestRefLayerByZ(0.61) === 2, 'nearestRefLayerByZ(0.61) → index 2 (z=0.6)', api.nearestRefLayerByZ(0.61));
  check(api.nearestRefLayerByZ(0.79) === 3, 'nearestRefLayerByZ(0.79) → index 3 (z=0.8)', api.nearestRefLayerByZ(0.79));
  api.syncReferenceLayers(true);
  const vis = meshes.map(m => m && m.visible);
  check(vis.join(',') === 'true,true,true,false', 'Z-based sync: primary z 0.2–0.61 → ref layers 0–2 visible, 3 hidden (fraction map would show 0–3)', vis.join(','));
}

// ===========================================================================
// Model ghost overlay (original mesh, transparent, never above bead data)
// ===========================================================================

// --- Ghost UI elements exist by id ---
['ghost-mode-off', 'ghost-mode-full', 'ghost-mode-range', 'ghost-opacity',
 'ghost-opacity-value', 'ghost-status', 'card-display',
 'display-ghost-section', 'display-render-section', 'display-features-section',
 'display-policy-section', 'ghost-mode-group'].forEach((id) => {
  check(new RegExp('id="' + id + '"').test(html), 'ghost UI element #' + id + ' exists');
});

// --- Ghost mode + opacity wiring ---
check(/data-ghost-mode="off"/.test(html) && /data-ghost-mode="full"/.test(html) && /data-ghost-mode="range"/.test(html),
  'ghost mode selector has all 3 states (off/full/range)');
check(/setGhostMode\(btn\.dataset\.ghostMode\)/.test(html) || /setGhostMode\(btn\.dataset\[/.test(html),
  'ghost mode buttons wired to setGhostMode');
check(/id="ghost-opacity"[^>]*min="0\.05"[^>]*max="0\.6"/.test(html),
  'ghost opacity slider range 0.05–0.6');
check(/value="0\.18"/.test(html), 'ghost default opacity ~0.18');
check(/GhostOverlay\.opacity = /.test(html) && /material\.opacity = GhostOverlay\.opacity/.test(html),
  'opacity slider drives ghost material opacity');

// --- Two-pass jello transparency, ghost below bead meshes ---
check(/THREE\.BackSide/.test(html) && /THREE\.FrontSide/.test(html),
  'ghost two-pass render (BackSide + FrontSide meshes)');
check(/depthWrite:\s*false/.test(html), 'ghost materials depthWrite:false (never hides beads)');
check(/transparent:\s*true/.test(html), 'ghost materials transparent:true');
check(/GHOST_RENDER_ORDER = -10/.test(html) && /renderOrder = GHOST_RENDER_ORDER/.test(html),
  'ghost renderOrder (-10) below bead meshes (default 0)');
check(/renderer\.localClippingEnabled = true/.test(html), 'renderer.localClippingEnabled = true');

// --- Layer-range clipping planes (spec-exact) ---
check(/new THREE\.Plane\(new THREE\.Vector3\(0,\s*0,\s*-1\), maxZ\)/.test(html),
  'range clip keeps z<=max: Plane((0,0,-1), maxZ)');
check(/new THREE\.Plane\(new THREE\.Vector3\(0,\s*0,\s*1\), -minZ\)/.test(html),
  'range clip keeps z>=min: Plane((0,0,1), -minZ)');
check(/parsedLayers\[curMin\]\.z/.test(html) && /parsedLayers\[curMax\]\.z/.test(html),
  'clip bounds mapped from parsedLayers[curMin/curMax].z');
check(/updateGhostClipping\(\)/.test(html) && /typeof updateGhostClipping === 'function'\) updateGhostClipping\(\);/.test(html),
  'updateGhostClipping driven by layer slider changes');

// --- Ghost alignment: XY on toolpath bounds center, min-Z on first layer ---
check(/globalBounds\.cx/.test(html) && /globalBounds\.cy/.test(html) && /parsedLayers\[0\]\.z/.test(html),
  'ghost aligns XY to toolpath bounds center, min-Z to first layer z');

// --- Zero new dependencies: hand-rolled STL parser, no new external scripts ---
check(/function parseBinaryStl\(buffer\)/.test(html), 'hand-rolled binary STL parser present (no library)');
check(/getUint32\(80, true\)/.test(html) && /\* 50/.test(html), 'STL parser reads 84-byte header + 50 bytes/facet');
check(/computeVertexNormals\(\)/.test(html), 'ghost geometry gets computed vertex normals');
check(/fetch\('\/api\/model\.stl'\)/.test(html), 'ghost fetches /api/model.stl');
{
  const extSrc = (html.match(/<script src="http[^"]*"/g) || []);
  check(extSrc.length === 2, 'no new external <script src> added (still exactly 2 CDN scripts)', extSrc.join(' | '));
  const serverSrc = fs.readFileSync(path.join(__dirname, '..', 'server.py'), 'utf8');
  check(/\/api\/model\.stl/.test(serverSrc) && /3d_benchy\.stl/.test(serverSrc),
    'server.py serves /api/model.stl from tests/fixtures/3d_benchy.stl');
  check(/model\/stl/.test(serverSrc) && /Content-Length/.test(serverSrc),
    'model.stl served binary with Content-Type + Content-Length');
  check(/root_dir = os\.path\.dirname\(DIRECTORY\)/.test(serverSrc),
    'model.stl endpoint follows existing root_dir pattern');
}

// --- parseBinaryStl functional pin: 1-triangle STL round-trips exactly ---
{
  const m = html.match(/function parseBinaryStl\(buffer\) \{[\s\S]*?\n\}/);
  check(!!m, 'parseBinaryStl extracted for functional test');
  if (m) {
    const parseBinaryStl = new Function(m[0] + '\nreturn parseBinaryStl;')();
    const buf = new ArrayBuffer(84 + 50);
    const dv = new DataView(buf);
    dv.setUint32(80, 1, true);
    dv.setFloat32(84 + 12 + 0, 1.5, true);
    dv.setFloat32(84 + 12 + 4, -2.5, true);
    dv.setFloat32(84 + 12 + 8, 0.25, true);
    dv.setFloat32(84 + 12 + 12, 10, true);
    dv.setFloat32(84 + 12 + 16, 20, true);
    dv.setFloat32(84 + 12 + 20, 30, true);
    dv.setFloat32(84 + 12 + 24, -1, true);
    dv.setFloat32(84 + 12 + 28, -2, true);
    dv.setFloat32(84 + 12 + 32, -3, true);
    const pos = parseBinaryStl(buf);
    check(pos.length === 9, '1 facet → 9 position floats', 'got ' + pos.length);
    check(pos[0] === 1.5 && pos[1] === -2.5 && pos[2] === 0.25, 'vertex 0 round-trips bit-exact', Array.from(pos.slice(0, 3)).join(','));
    check(pos[3] === 10 && pos[8] === -3, 'vertices 1–2 round-trip', Array.from(pos.slice(3)).join(','));
    let threw = false;
    try { parseBinaryStl(new ArrayBuffer(10)); } catch (e) { threw = true; }
    check(threw, 'truncated STL header throws (no silent misparse)');
  }
}

// --- Menu consolidation: every pre-existing control id still present exactly once ---
['cam-iso', 'cam-dimetric', 'cam-trimetric', 'cam-top', 'cam-front', 'cam-side',
 'chk-outer-wall', 'chk-inner-wall', 'chk-overhang', 'chk-seam-start', 'chk-seam-end',
 'sel-seam-shape', 'seam-shape-badge', 'chk-infill', 'chk-solid-skin', 'chk-bridge',
 'chk-brim', 'chk-support', 'chk-skirt', 'chk-aero', 'chk-travel', 'sel-overhang-angle',
 'layer-slider', 'layer-min-slider', 'intralayer-slider', 'btn-recompute-thermal',
 'chk-volumetric', 'chk-squish-droop', 'chk-print-physics', 'chk-wave-stabilizer',
 'chk-nozzle-indicator', 'input-nozzle-temp', 'input-bed-temp', 'input-ambient-temp',
 'color-legend-bar', 'legend-min', 'legend-mid', 'legend-max',
 'btn-comparison-mode', 'btn-sync-views', 'btn-vp-diff', 'btn-swap-compare', 'btn-contrast-diff',
 'btn-load-reference', 'layer-track-highlight', 'current-layer-max', 'layer-range-display'].forEach((id) => {
  const n = (html.match(new RegExp('id="' + id + '"', 'g')) || []).length;
  check(n === 1, 'pre-existing #' + id + ' present exactly once', 'found ' + n);
});

// --- Mobile: Display-card labels never display:none, no page-overflow CSS ---
check(!/#card-display[^{]*\{[^}]*display:\s*none/.test(html) &&
      !/#card-display[^{]*\.toggle-chip span[^}]*display:\s*none/.test(html),
  'no display:none rule hides Display-card labels at any width');
check(/@media \(max-width: 540px\)[\s\S]{0,3000}?#card-display/.test(html),
  'mobile <=540px rules scope the Display card (smaller font/wrap, no overflow)');

console.log(failures === 0 ? '\nALL COMPARISON UI WIRING CHECKS PASSED' : `\n${failures} CHECK(S) FAILED`);
process.exit(failures === 0 ? 0 : 1);
