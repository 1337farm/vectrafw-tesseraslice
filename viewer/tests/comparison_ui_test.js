#!/usr/bin/env node
/**
 * Static wiring tests for the single-pane viewer (split view removed) and topbar overflow fix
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

// --- Reference split view removed (G-code diffing lives in scripts/diff_* ) ---
for (const id of ['btn-vp-diff', 'btn-comparison-mode', 'webgl-canvas-secondary', 'viewport-secondary', 'btn-sync-views', 'btn-load-reference', 'btn-swap-compare', 'btn-contrast-diff']) {
  check(!new RegExp('id="' + id + '"').test(html), 'split-view id removed: #' + id);
}
for (const fn of ['setComparisonMode', 'initSecondaryRenderer', 'syncCameraToReference', 'syncReferenceLayers', 'updateDiffOverlay', 'parseReferenceBuffer', 'parseVirReference', 'parseGcodeReference', 'buildRefLayerMesh', 'nearestRefLayerByZ', 'updateSecondarySize', 'isDiffMode', 'setDiffContrast']) {
  check(!new RegExp('function ' + fn + '\\(').test(html), 'split-view function removed: ' + fn + '()');
}
for (const sym of ['comparisonActive', 'refRenderer', 'refScene', 'refCamera', 'refControls', 'refLayers', 'refMeshes', 'refBounds', 'refLoaded', 'refToolpathGroup', 'cameraSyncEnabled', 'diffSwap', 'diffContrast', 'REF_COLOR', 'REF_ACCENT', 'REF_WIRE']) {
  check(!new RegExp('\\b' + sym + '\\b').test(html), 'split-view global removed: ' + sym);
}
check(!/comparison-mode/.test(html), 'no comparison-mode CSS/class left');
check(!/comparison-toggle/.test(html), 'no comparison-toggle CSS left');
check(!/diff-only/.test(html), 'no diff-only CSS left');
check(!/vp-diff/.test(html), 'no vp-diff CSS/class left');

// --- Scaffolding bugfixes (A3) ---
check(/const fullLabel = btnFull\.querySelector\('\.vp-label'\);/.test(html), 'fullLabel declared in setViewportHeightMode (no ReferenceError)');
// the scaffolding bug was the SAME documentElement.classList.remove line twice in a row;
// legitimate single removals exist in several branches, so assert no consecutive duplicates
check(!/document\.documentElement\.classList\.remove\('vp-fullscreen-active'\);\s*\n\s*document\.documentElement\.classList\.remove\('vp-fullscreen-active'\);/.test(html), 'no consecutive duplicated vp-fullscreen-active removal lines');

// --- Topbar overflow fix (BROKEN-003) ---
check(/id="topbar-controls"/.test(html), 'topbar-controls wrapper exists');
check(/id="btn-topbar-more"/.test(html) && /id="topbar-more-menu"/.test(html), 'overflow ⋯ menu button + panel exist');
check(/function layoutTopbar\(\)/.test(html), 'layoutTopbar() defined');
check(/lastTopbarWidth/.test(html) && /if \(w === lastTopbarWidth\) return;/.test(html), 'layoutTopbar guarded against ResizeObserver feedback loop (width-change guard)');
check(/#viewport-topbar\s*\{[^}]*overflow-x:\s*auto/s.test(html) === false && /#topbar-controls\s*\{[^}]*overflow-x:\s*auto/s.test(html), 'overflow scroll is on #topbar-controls, not #viewport-topbar (menu not clipped)');
check(/<\/div>\s*\n\s*<!-- NOTE: the menu must NOT live inside/.test(html) || /id="topbar-more-menu"><\/div>\s*\n\s*<\/div>/.test(html), 'topbar-more-menu is a child of #viewport-topbar, not of the overflow container');
check(/#topbar-controls\s*\{[^}]*overflow-x:\s*auto/s.test(html), 'topbar-controls scrolls horizontally (never off-page)');
check(/ResizeObserver[\s\S]{0,200}layoutTopbar/.test(html) || /layoutTopbar\(\)/.test(html), 'layoutTopbar hooked to resize');

// --- Base layout sanity for single-pane viewer ---
check(/#viewport-container\s*\{[^}]*flex-direction:\s*column/s.test(html), 'viewport-container base direction is column');
check(/id="viewport-primary"/.test(html) && /id="webgl-canvas"/.test(html), 'single primary pane + canvas present');

// --- Mobile rules (no per-pane topbar left) ---
check(!/viewport-primary \.viewport-topbar/.test(html), 'no per-pane topbar markup (single-pane mode)');
check(/@media \(max-width: 540px\)[\s\S]*?\.vp-tab-btn \.vp-label\s*\{\s*display:\s*none/s.test(html), 'mobile: topbar button labels icon-only at <=540px');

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
 'layer-track-highlight', 'current-layer-max', 'layer-range-display'].forEach((id) => {
  const n = (html.match(new RegExp('id="' + id + '"', 'g')) || []).length;
  check(n === 1, 'pre-existing #' + id + ' present exactly once', 'found ' + n);
});

// --- Mobile: Display-card labels never display:none, no page-overflow CSS ---
check(!/#card-display[^{]*\{[^}]*display:\s*none/.test(html) &&
      !/#card-display[^{]*\.toggle-chip span[^}]*display:\s*none/.test(html),
  'no display:none rule hides Display-card labels at any width');
check(/@media \(max-width: 540px\)[\s\S]{0,3000}?#card-display/.test(html),
  'mobile <=540px rules scope the Display card (smaller font/wrap, no overflow)');

console.log(failures === 0 ? '\nALL VIEWER WIRING CHECKS PASSED (split view removed)' : `\n${failures} CHECK(S) FAILED`);
process.exit(failures === 0 ? 0 : 1);
