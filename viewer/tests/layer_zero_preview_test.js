// Regression test for Issue 1 & Issue 2:
// 1. Layer 0 immediate visibility upon slicing without requiring browser reload.
// 2. Skirt distinction from outer wall (proper role and color separation).
//
// Guards:
// - Slicing entry points (prepareForSlice, beginLiveSlice, sliceAndLoad) explicitly initialize
//   `intralayer-slider` value = '1000' so layer 0 (and all layers) default to 100% drawn upon load.
// - Layer scrubbing (input on #layer-slider / #v-layer-slider) defaults `intraRatio = 1.0` when
//   not playing, preventing blanking when selecting layer 0.
// - ROLE_COLORS includes dedicated `skirt` color distinct from `outerWall` and `innerWall`.
// - `mapRoleFromPacket` and `streamRoleKey` map role code 9 to `'skirt'`, preventing skirt from being misidentified as wall.
//
// Run: node viewer/tests/layer_zero_preview_test.js (exit 0 = pass)
'use strict';
const fs = require('fs');
const path = require('path');

const src = fs.readFileSync(path.join(__dirname, '..', 'main.js'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) {
    console.log('ok   - ' + name);
  } else {
    failures++;
    console.error('FAIL - ' + name);
  }
}

// Check 1: prepareForSlice initializes intralayer-slider to 1000
check('prepareForSlice sets intralayer-slider value = "1000"',
  /function prepareForSlice\(\w*[\s\S]*?intralayer-slider[\s\S]*?value\s*=\s*['"]1000['"]/.test(src));

// Check 2: beginLiveSlice initializes intralayer-slider to 1000
check('beginLiveSlice sets intralayer-slider value = "1000"',
  /function beginLiveSlice\([\s\S]*?intralayer-slider[\s\S]*?value\s*=\s*['"]1000['"]/.test(src));

// Check 3: sliceAndLoad initializes intralayer-slider to 1000
check('sliceAndLoad sets intralayer-slider value = "1000"',
  /async function sliceAndLoad\(.*?\)[\s\S]*?intralayer-slider[\s\S]*?value\s*=\s*['"]1000['"]/.test(src));

// Check 4: activeIntraRatio is defined and returns 1.0 when not playing (no blank layer 0)
const mActiveIntra = src.match(/function activeIntraRatio\(\)\s*\{[\s\S]*?\n\}/);
check('activeIntraRatio is defined in main.js', !!mActiveIntra);
if (mActiveIntra) {
  const activeIntraPaused = new Function('document', 'Playback', mActiveIntra[0] + '; return activeIntraRatio;')({
    getElementById: (id) => id === 'intralayer-slider' ? { value: '0' } : null
  }, { isPlaying: false });
  check('activeIntraRatio returns 1.0 when !Playback.isPlaying, even if intralayer-slider value is 0', activeIntraPaused() === 1.0);

  const activeIntraPlaying = new Function('document', 'Playback', mActiveIntra[0] + '; return activeIntraRatio;')({
    getElementById: (id) => id === 'intralayer-slider' ? { value: '350' } : null
  }, { isPlaying: true });
  check('activeIntraRatio returns slider ratio when Playback.isPlaying', Math.abs(activeIntraPlaying() - 0.35) < 1e-4);
}

check('layer slider event uses activeIntraRatio()',
  /layerSlider\.addEventListener\('input'[\s\S]*?buildToolpathMeshes\(\s*val,\s*activeIntraRatio\(\)\s*\)/.test(src));
check('v-layer slider event uses activeIntraRatio()',
  /vLayerSlider\.addEventListener\('input'[\s\S]*?buildToolpathMeshes\(\s*val,\s*activeIntraRatio\(\)\s*\)/.test(src));
check('.btn-mini[data-mode] uses activeIntraRatio()',
  /\.btn-mini\[data-mode\][\s\S]*?buildToolpathMeshes\([^,]+,\s*activeIntraRatio\(\)\s*\)/.test(src));
check('checkbox toggles use activeIntraRatio()',
  /chk-outer-wall[\s\S]*?buildToolpathMeshes\([^,]+,\s*activeIntraRatio\(\)\s*\)/.test(src));
check('sel-overhang-angle uses activeIntraRatio()',
  /sel-overhang-angle[\s\S]*?buildToolpathMeshes\([^,]+,\s*activeIntraRatio\(\)\s*\)/.test(src));
check('btn-recompute-thermal uses activeIntraRatio()',
  /btn-recompute-thermal[\s\S]*?buildToolpathMeshes\([^,]+,\s*activeIntraRatio\(\)\s*\)/.test(src));
check('btn-step-next uses activeIntraRatio()',
  /'btn-step-next'[\s\S]*?buildToolpathMeshes\(\s*curLayer,\s*activeIntraRatio\(\)\s*\)/.test(src));
check('btn-step-prev uses activeIntraRatio()',
  /'btn-step-prev'[\s\S]*?buildToolpathMeshes\(\s*curLayer,\s*activeIntraRatio\(\)\s*\)/.test(src));

// Check 5: sel-overhang-angle change handler guards parsedLayers[l].moves = null with if (virContainerContext)
check('sel-overhang-angle change handler guards parsedLayers[l].moves = null with if (virContainerContext)',
  /if\s*\(virContainerContext\)\s*\{\s*for\s*\(\s*let\s+l\s*=\s*0;\s*l\s*<\s*parsedLayers\.length;\s*l\+\+\s*\)\s*\{\s*parsedLayers\[l\]\.moves\s*=\s*null;\s*\}\s*\}/.test(src));

// Check 6: ROLE_COLORS includes skirt color distinct from walls
check('ROLE_COLORS has skirt entry', /skirt:\s*new\s+THREE\.Color\(0x[0-9a-fA-F]+\)/.test(src));
const outerMatch = src.match(/outerWall:\s*new\s+THREE\.Color\((0x[0-9a-fA-F]+)\)/);
const innerMatch = src.match(/innerWall:\s*new\s+THREE\.Color\((0x[0-9a-fA-F]+)\)/);
const skirtMatch = src.match(/skirt:\s*new\s+THREE\.Color\((0x[0-9a-fA-F]+)\)/);
check('outerWall, innerWall, and skirt have defined hex colors', !!(outerMatch && innerMatch && skirtMatch));
if (outerMatch && innerMatch && skirtMatch) {
  check('skirt color is distinct from outerWall', skirtMatch[1].toLowerCase() !== outerMatch[1].toLowerCase());
  check('skirt color is distinct from innerWall', skirtMatch[1].toLowerCase() !== innerMatch[1].toLowerCase());
}

// Check 6: mapRoleFromPacket maps VIR role code 9 to 'skirt'
check('mapRoleFromPacket maps code 9 to skirt',
  /function mapRoleFromPacket\(pkt, isExtrude\) \{[\s\S]*?roleCode === 9[\s\S]*?return\s+['"]skirt['"]/.test(src));

// Check 7: streamRoleKey maps VIR role code 9 to 'skirt'
check('streamRoleKey maps code 9 to skirt',
  /function streamRoleKey\(code, isExt\) \{[\s\S]*?case\s+9:\s*return\s+['"]skirt['"]/.test(src));

// Check 8: beginLiveSlice resets virContainerContext = null
check('beginLiveSlice resets virContainerContext = null',
  /function beginLiveSlice[\s\S]*?virContainerContext\s*=\s*null;/.test(src));

// Check 9: addStreamedLayer and sliceAndLoad update current-layer-max and meta-layers
check('addStreamedLayer updates current-layer-max',
  /function addStreamedLayer[\s\S]*?current-layer-max[\s\S]*?textContent\s*=\s*String\(li\)/.test(src));
check('sliceAndLoad updates current-layer-max',
  /async function sliceAndLoad[\s\S]*?current-layer-max[\s\S]*?textContent\s*=\s*String\(top\)/.test(src));

// Check 10: sliceAndLoad calls buildToolpathMeshes(top, 1.0, true)
check('sliceAndLoad calls buildToolpathMeshes(top, 1.0, true)',
  /async function sliceAndLoad[\s\S]*?buildToolpathMeshes\(\s*top,\s*1\.0,\s*true\s*\)/.test(src));

// Check 11: buildToolpathMeshes never poisons cachedLayerMeshes with empty group placeholder
check('buildToolpathMeshes never poisons cachedLayerMeshes with empty group placeholder',
  !/cachedLayerMeshes\[[^\]]+\]\s*=\s*\{\s*group:\s*new\s+THREE\.Group\(\)/.test(src));

// Check 12: buildToolpathMeshes and invalidateLayerMeshCache cancel progressiveTimer
check('invalidateLayerMeshCache cancels progressiveTimer',
  /function invalidateLayerMeshCache\(\)\s*\{[\s\S]*?if\s*\(\s*progressiveTimer\s*\)\s*\{[\s\S]*?cancelAnimationFrame\(progressiveTimer\)/.test(src));
check('buildToolpathMeshes cancels progressiveTimer on entry',
  /function buildToolpathMeshes\([^)]*\)\s*\{[\s\S]*?if\s*\(\s*progressiveTimer\s*\)\s*\{[\s\S]*?cancelAnimationFrame\(progressiveTimer\)/.test(src));

// Check 13: prepareForSlice resets streamState and activates slicingActive
check('prepareForSlice resets streamState and marks slicingActive',
  /function prepareForSlice\([^)]*\)\s*\{[\s\S]*?streamState\s*=\s*null;[\s\S]*?window\.__slicingActive\s*=\s*true;[\s\S]*?classList\.add\('slicing-active'\)/.test(src));

// Check 14: fetchFileWithFallbacks uses no-store cache
check('fetchFileWithFallbacks requests with cache: "no-store"',
  /fetch\(\s*p\s*,\s*\{\s*cache:\s*['"]no-store['"]\s*\}\s*\)/.test(src));

// Check 15: addStreamedLayer updates meta-time and meta-filament
check('addStreamedLayer updates meta-time and meta-filament',
  /function addStreamedLayer[\s\S]*?meta-time[\s\S]*?meta-filament/.test(src));

// Check 16: sliceAndLoad updates hud-file-name and synthesizes RGB565 thumbnail
check('sliceAndLoad updates hud-file-name and synthesizes RGB565 thumbnail',
  /async function sliceAndLoad[\s\S]*?hud-file-name[\s\S]*?synthesizeRgb565Thumbnail\(parsedLayers,\s*globalBounds\)/.test(src));

if (failures) {
  console.error(failures + ' check(s) failed');
  process.exit(1);
}
console.log('PASS: Layer 0 immediate preview and skirt role separation verified');
