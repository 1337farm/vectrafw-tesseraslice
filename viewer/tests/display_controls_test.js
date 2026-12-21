// Regression test: the three dead sidebar control groups on ?v2=1 actually
// drive the wasm renderer (CLAIM-1154). Camera presets map to absolute
// view directions, the Feature Visibility Filter maps to feature-mask
// bits, and the Volumetric card maps to render-flag bits — all pure fns
// in viewer_native.js, extracted + eval'd here. Wiring (regex) pins each
// sidebar element to its export call.
//
// Run: node viewer/tests/display_controls_test.js   (exit 0 = pass)
'use strict';
const fs = require('fs');
const path = require('path');

const js = fs.readFileSync(path.join(__dirname, '..', 'viewer_native.js'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { failures++; console.error('FAIL - ' + name); }
}

function extract(name, params) {
  const re = new RegExp('function ' + name + '\\(' + params + '\\) \\{[\\s\\S]*?\\n  \\}');
  const m = js.match(re);
  check(name + ' source is extractable for eval', !!m);
  if (!m) return null;
  return new Function(m[0] + '\nreturn ' + name + ';')(); // eslint-disable-line no-new-func
}

// ---- camera presets: angles ----
const camPresetAngles = (function () {
  const vm = js.match(/var CAM_PRESETS = \{[\s\S]*?\n  \};/);
  check('CAM_PRESETS map is extractable for eval', !!vm);
  const re = /function camPresetAngles\(id\) \{[\s\S]*?\n  \}/;
  const m = js.match(re);
  check('camPresetAngles source is extractable for eval', !!m);
  if (!vm || !m) return null;
  return new Function(vm[0] + '\n' + m[0] + '\nreturn camPresetAngles;')(); // eslint-disable-line no-new-func
})();
if (camPresetAngles) {
  check('iso is a 3/4 view (yaw<0, pitch~34)',
    JSON.stringify(camPresetAngles('cam-iso')) === JSON.stringify([-40.1, 34.4]));
  check('dimetric differs from iso',
    JSON.stringify(camPresetAngles('cam-dimetric')) !== JSON.stringify(camPresetAngles('cam-iso')));
  check('front looks along -Y (yaw -90, level)',
    JSON.stringify(camPresetAngles('cam-front')) === JSON.stringify([-90, 0]));
  check('side looks along -X (yaw 0, level)',
    JSON.stringify(camPresetAngles('cam-side')) === JSON.stringify([0, 0]));
  check('top is overhead (pitch 88.8)',
    JSON.stringify(camPresetAngles('cam-top')) === JSON.stringify([0, 88.8]));
  check('unknown id returns null', camPresetAngles('cam-nope') === null);
  // Distinctness: every button must visibly move the camera.
  const ids = ['cam-iso', 'cam-dimetric', 'cam-trimetric', 'cam-top', 'cam-front', 'cam-side'];
  const seen = {};
  ids.forEach((id) => { seen[JSON.stringify(camPresetAngles(id))] = id; });
  check('all six presets are distinct views', Object.keys(seen).length === 6);
}

// ---- feature mask ----
const featureMaskFor = extract('featureMaskFor', 'st');
if (featureMaskFor) {
  const ALL = 0x003FFFFF;
  const all = { outer: 1, inner: 1, skin: 1, infill: 1, bridge: 1, overhang: 1, support: 1, travel: 1, nozzle: 1 };
  check('everything checked = ALL bits', featureMaskFor(all) === ALL);
  const noOuter = Object.assign({}, all, { outer: 0 });
  check('outer clears bit 1 only', featureMaskFor(noOuter) === ((ALL & ~(1 << 1)) >>> 0));
  check('travel clears bit 0 only',
    featureMaskFor(Object.assign({}, all, { travel: 0 })) === ((ALL & ~(1 << 0)) >>> 0));
  check('support clears bits 6+8 (support+brim)',
    featureMaskFor(Object.assign({}, all, { support: 0 })) === ((ALL & ~((1 << 6) | (1 << 8))) >>> 0));
  check('nozzle clears bits 13+21 (orifice+toolhead)',
    featureMaskFor(Object.assign({}, all, { nozzle: 0 })) === ((ALL & ~((1 << 13) | (1 << 21))) >>> 0));
  check('overhang clears bit 7',
    featureMaskFor(Object.assign({}, all, { overhang: 0 })) === ((ALL & ~(1 << 7)) >>> 0));
  check('reticle/debug chrome (14..20) survive full uncheck',
    (featureMaskFor({}) & 0x1FC000) === 0x1FC000);
}

// ---- render flags ----
const renderFlagsFor = extract('renderFlagsFor', 'st');
if (renderFlagsFor) {
  check('defaults (vol+tube+squish) = SMOOTH|DROOP = 3',
    renderFlagsFor({ volumetric: 1, tube: 1, squish: 1, wave: 0 }) === 3);
  check('volumetric off adds LINES (8)',
    renderFlagsFor({ volumetric: 0, tube: 1, squish: 1, wave: 0 }) === 11);
  check('wave on adds WAVE (4)',
    renderFlagsFor({ volumetric: 1, tube: 1, squish: 1, wave: 1 }) === 7);
  check('everything off = lines only',
    renderFlagsFor({ volumetric: 0, tube: 0, squish: 0, wave: 0 }) === 8);
  check('tube off clears SMOOTH (1)',
    renderFlagsFor({ volumetric: 1, tube: 0, squish: 1, wave: 0 }) === 2);
  check('editor on adds EDITOR (16)',
    renderFlagsFor({ volumetric: 1, tube: 1, squish: 1, wave: 0, editor: 1 }) === 19);
  check('realistic on adds REALISTIC (32)',
    renderFlagsFor({ volumetric: 1, tube: 1, squish: 1, wave: 0, realistic: 1 }) === 35);
}

// ---- wiring: each control reaches its wasm export ----
check('cam buttons call viz_camera_set_view', /W\.viz_camera_set_view\(a\[0\], a\[1\]\)/.test(js));
check('cam click still fits + presents', /viz_camera_set_view[\s\S]{0,200}fitAndPresent\(\)/.test(js));
check('cam fallback fits when export missing', /else fitAndPresent\(\)/.test(js));
check('filter boxes wired to viz_set_feature_mask',
  /FILTER_BOXES[\s\S]{0,300}W\.viz_set_feature_mask\(featureMaskFor\(st\)\)/.test(js) ||
  /W\.viz_set_feature_mask\(featureMaskFor\(st\)\)/.test(js));
check('volumetric card wired to viz_set_render_flags', /W\.viz_set_render_flags\(renderFlagsFor\(st\)\)/.test(js));
check('nozzle toggle funnels through the mask', /chk-nozzle-indicator[\s\S]{0,400}applyFeatureFilter/.test(js));
['chk-outer-wall', 'chk-inner-wall', 'chk-infill', 'chk-solid-skin',
 'chk-bridge', 'chk-overhang', 'chk-support', 'chk-travel',
 'chk-skirt', 'chk-hole-wall', 'chk-aero', 'chk-brick'].forEach((id) => {
  check('filter listens on ' + id, js.indexOf(id) !== -1);
});
if (featureMaskFor) {
  const allOn = { outer: 1, inner: 1, skin: 1, infill: 1, bridge: 1, support: 1, overhang: 1, travel: 1, nozzle: 1, skirt: true, aero: true, hole: true, brick: true };
  check('skirt off clears bit 9', featureMaskFor({ ...allOn, skirt: false }) === (0x003FFFFF & ~(1 << 9)));
  check('aero off clears bit 10', featureMaskFor({ ...allOn, aero: false }) === (0x003FFFFF & ~(1 << 10)));
  check('hole off clears bit 11', featureMaskFor({ ...allOn, hole: false }) === (0x003FFFFF & ~(1 << 11)));
  check('brick off clears bit 12', featureMaskFor({ ...allOn, brick: false }) === (0x003FFFFF & ~(1 << 12)));
}
['cam-iso', 'cam-dimetric', 'cam-trimetric', 'cam-top', 'cam-front', 'cam-side'].forEach((id) => {
  check('preset map covers ' + id, new RegExp("'" + id + "': \\[").test(js));
});
['chk-volumetric', 'chk-tube-shader', 'chk-squish-droop', 'chk-wave-stabilizer', 'chk-nozzle-indicator', 'btn-mode-cad', 'btn-mode-render'].forEach((id) => {
  check('volumetric card listens on ' + id, js.indexOf(id) !== -1);
});
const html = fs.readFileSync(path.join(__dirname, '..', 'index.html'), 'utf8');
const cadIdx = html.indexOf('id="btn-mode-cad"');
const rndIdx = html.indexOf('id="btn-mode-render"');
check('Slicer button precedes Photo button in DOM', cadIdx !== -1 && rndIdx !== -1 && cadIdx < rndIdx);
check('Slicer button is active on boot', /class="btn-mini active"\s+id="btn-mode-cad"[^>]*>Slicer<\/button>/.test(html));
check('Photo button is inactive on boot', /class="btn-mini"\s+id="btn-mode-render"[^>]*>Photo<\/button>/.test(html));
check('legacy mode checkboxes removed from markup', !html.includes('chk-editor-mode') && !html.includes('chk-realistic-mode'));

check('0° FOV passes directly to viz_set_fov as true Orthographic (no 15° clamp)',
  html.includes('Orthographic (parallel)') && !js.includes('Math.max(15, d)') && js.includes("'0° Ortho'"));
check('FOV slider wired to viz_set_fov', /function applyFov[\s\S]{0,400}W\.viz_set_fov/.test(js) && /rng-camera-fov[\s\S]{0,250}applyFov/.test(js));
check('progressive PT step wired to viz_pt_step', /W\.viz_pt_step\(\)/.test(js));
check('Render toggle preserves brim/skirt/support checkboxes', !/savedPreRealistic = \{\s*support:/.test(js));
check('Render toggle preserves camera FOV and framing', !/applyRenderFlags[\s\S]{0,400}viz_set_fov/.test(js));
check('Print Oddities card and default clean preset exist',
  html.includes('id="card-print-defects"') &&
  /class="btn-mini active"\s+data-defect="clean"/.test(html) &&
  html.includes('data-defect="mild"') &&
  html.includes('data-defect="wet"') &&
  html.includes('data-defect="noretract"'));
['rng-def-string', 'rng-def-retract', 'rng-def-moisture', 'rng-def-zits', 'rng-def-ringing', 'rng-def-under'].forEach((id) => {
  check('defect slider ' + id + ' exists and is wired', html.includes('id="' + id + '"') && js.includes(id));
});
check('defect controls wired to viz_set_defects', /W\.viz_set_defects\(/.test(js));

if (failures) { console.error('FAILURES: ' + failures); process.exit(1); }
console.log('display_controls: all checks passed');
