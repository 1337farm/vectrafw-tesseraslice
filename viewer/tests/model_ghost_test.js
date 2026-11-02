#!/usr/bin/env node
/**
 * Playwright assertions for the model ghost overlay (viewer/index.html).
 *
 * Verifies, against a running viewer (default http://localhost:8080/):
 *   ghost toggle on (a ghost mesh exists in `scene` and is visible),
 *   layer-range mode (clipping planes update when sliders move),
 *   opacity slider (material opacity changes),
 *   ghost/bead draw order (ghost renderOrder below bead meshes),
 *   ghost alignment (XY on toolpath bounds center, min-Z on first layer Z),
 *   mobile 390px (Display labels visible, no horizontal page overflow),
 *   and console/page errors.
 *
 * Run AFTER viewer/tests/ui_automation.js (needs python3 viewer/server.py
 * on :8080 serving the /api/model.stl endpoint):
 *   NODE_PATH=$PWD/tools/playwright/node_modules \
 *   PLAYWRIGHT_BROWSERS_PATH=$PWD/tools/playwright/browsers \
 *     node viewer/tests/model_ghost_test.js
 *
 * Env overrides: VIEWER_URL (default http://localhost:8080/),
 *                SHOTS_DIR  (default /home/fff/pw/ghost_shots)
 *
 * Exit 0 = all checks passed. Screenshots + results.json land in SHOTS_DIR.
 */
'use strict';

const path = require('path');
const fs = require('fs');

const { chromium } = require('playwright');

const BASE = process.env.VIEWER_URL || 'http://localhost:8080/';
const SHOTS = process.env.SHOTS_DIR || '/home/fff/pw/ghost_shots';
fs.mkdirSync(SHOTS, { recursive: true });

const results = [];
function rec(name, ok, detail) {
  results.push({ name, ok: !!ok, detail: detail || '' });
  console.log(`${ok ? '  ok  ' : '  FAIL'} ${name}${detail ? '  (' + detail + ')' : ''}`);
}

(async () => {
  const browser = await chromium.launch({
    headless: true,
    args: ['--enable-unsafe-swiftshader', '--use-angle=swiftshader', '--no-sandbox'],
  });
  const page = await browser.newPage({ viewport: { width: 1680, height: 1000 } });
  const shot = async (name) => {
    try { await page.screenshot({ path: path.join(SHOTS, name), timeout: 60000 }); }
    catch (e) { console.log('  (screenshot skipped: ' + name + ')'); }
  };

  const consoleErrors = [];
  page.on('console', (m) => { if (m.type() === 'error') consoleErrors.push(m.text()); });
  page.on('pageerror', (e) => consoleErrors.push('PAGEERROR: ' + e.message));

  const click = (sel) => page.evaluate((s) => { document.querySelector(s).click(); }, sel);

  await page.goto(BASE, { waitUntil: 'domcontentloaded', timeout: 30000 });
  await page.waitForFunction(() => typeof THREE !== 'undefined', null, { timeout: 30000 }).catch(() => {});
  await page.waitForFunction(() => typeof GhostOverlay !== 'undefined', null, { timeout: 15000 }).catch(() => {});
  rec('ghost: GhostOverlay state object exists', await page.evaluate(() => typeof GhostOverlay !== 'undefined'));

  // Boot: wait for streamed layers for stable bounds + first-layer Z
  // (progressive pump under SwiftShader is slow; indices below are dynamic)
  let booted = true;
  try {
    await page.waitForFunction(() => (typeof parsedLayers !== 'undefined') && parsedLayers.length >= 50, null, { timeout: 150000 });
  } catch (e) { booted = false; }
  const layerCount = await page.evaluate(() => (typeof parsedLayers !== 'undefined') ? parsedLayers.length : 0);
  rec('boot: parsedLayers streamed (>=50)', booted && layerCount >= 50, layerCount + ' layers');
  const LO = Math.max(5, Math.floor(layerCount * 0.2));
  const HI = Math.max(LO + 10, Math.floor(layerCount * 0.6));

  // G1: ghost off by default
  rec('ghost: off by default', await page.evaluate(() => GhostOverlay.mode === 'off' && GhostOverlay.meshes.length === 0));
  rec('ghost: #ghost-mode-off starts active', await page.evaluate(() => document.getElementById('ghost-mode-off').classList.contains('active')));

  // G2: toggle ghost full on — a ghost mesh must exist in scene and be visible
  await click('#ghost-mode-full');
  try {
    await page.waitForFunction(() => GhostOverlay.loaded && GhostOverlay.meshes.length === 2, null, { timeout: 60000 });
  } catch (e) { /* recorded below */ }
  rec('ghost: two meshes built after enabling', await page.evaluate(() => GhostOverlay.loaded && GhostOverlay.meshes.length === 2));
  const inScene = await page.evaluate(() => {
    const found = [];
    scene.traverse((o) => { if (GhostOverlay.meshes.includes(o)) found.push(o.uuid); });
    return found;
  });
  rec('ghost: both ghost meshes exist in scene', inScene.length === 2, `found=${inScene.length}`);
  rec('ghost: meshes visible in full mode', await page.evaluate(() => GhostOverlay.meshes.every((m) => m.visible)));
  const twoPass = await page.evaluate(() => ({
    sides: GhostOverlay.meshes.map((m) => m.material.side),
    transparent: GhostOverlay.meshes.every((m) => m.material.transparent === true),
    depthWrite: GhostOverlay.meshes.every((m) => m.material.depthWrite === false),
    order: GhostOverlay.meshes.map((m) => m.renderOrder),
  }));
  rec('ghost: two-pass jello (BackSide=1 + FrontSide=0)', twoPass.sides.includes(1) && twoPass.sides.includes(0), `sides=${twoPass.sides}`);
  rec('ghost: transparent + depthWrite false', twoPass.transparent && twoPass.depthWrite);
  const order = await page.evaluate(() => {
    let beadOrder = null;
    if (typeof currentToolpathGroup !== 'undefined' && currentToolpathGroup) {
      currentToolpathGroup.traverse((o) => { if (beadOrder === null && o.isMesh) beadOrder = o.renderOrder; });
    }
    return { ghost: GhostOverlay.meshes.map((m) => m.renderOrder), bead: beadOrder };
  });
  rec('ghost: renderOrder below bead meshes (draws first, beads on top)', order.ghost.every((o) => o < order.bead), `ghost=${order.ghost} bead=${order.bead}`);

  // G3: alignment — XY on toolpath bounds center, min-Z on first layer Z
  const align = await page.evaluate(() => {
    const g = GhostOverlay.meshes[0].geometry;
    g.computeBoundingBox();
    const bb = g.boundingBox;
    return {
      gx: (bb.min.x + bb.max.x) / 2, gy: (bb.min.y + bb.max.y) / 2, gz: bb.min.z,
      cx: globalBounds.cx, cy: globalBounds.cy, z0: parsedLayers[0].z,
      layers: parsedLayers.length,
    };
  });
  rec('ghost: XY centered on toolpath bounds center', Math.abs(align.gx - align.cx) < 3 && Math.abs(align.gy - align.cy) < 3,
    `ghost=(${align.gx.toFixed(2)},${align.gy.toFixed(2)}) bounds=(${align.cx.toFixed(2)},${align.cy.toFixed(2)})`);
  rec('ghost: min-Z matches first parsed layer z', Math.abs(align.gz - align.z0) < 0.05,
    `ghostMinZ=${align.gz.toFixed(3)} layer0z=${align.z0.toFixed(3)}`);

  // G4: opacity slider drives material opacity (incl. 0.05–0.6 clamp)
  await page.evaluate(() => {
    const s = document.getElementById('ghost-opacity');
    s.value = '0.4';
    s.dispatchEvent(new Event('input', { bubbles: true }));
  });
  rec('ghost: opacity 0.4 applied to both materials', await page.evaluate(() => GhostOverlay.meshes.every((m) => Math.abs(m.material.opacity - 0.4) < 1e-9)));
  await page.evaluate(() => {
    const s = document.getElementById('ghost-opacity');
    s.value = '0.9';
    s.dispatchEvent(new Event('input', { bubbles: true }));
  });
  rec('ghost: opacity clamps to max 0.6', await page.evaluate(() => Math.abs(GhostOverlay.opacity - 0.6) < 1e-9));
  await page.evaluate(() => {
    const s = document.getElementById('ghost-opacity');
    s.value = '0.18';
    s.dispatchEvent(new Event('input', { bubbles: true }));
  });

  // G5: layer-range mode — clipping planes follow the sliders live
  await click('#ghost-mode-range');
  await page.waitForTimeout(300);
  const range1 = await page.evaluate(([lo, hi]) => {
    const sMin = document.getElementById('layer-min-slider'), sMax = document.getElementById('layer-slider');
    sMin.value = String(lo); sMax.value = String(hi);
    syncLayerSlidersAndRender('max');
    const planes = GhostOverlay.meshes[0].material.clippingPlanes;
    return { n: planes.length, c0: planes[0] && planes[0].constant, c1: planes[1] && planes[1].constant, zMin: parsedLayers[lo].z, zMax: parsedLayers[hi].z };
  }, [LO, HI]);
  rec('ghost: range mode installs 2 clip planes', range1.n === 2, `planes=${range1.n}`);
  rec('ghost: clip planes match slider layer Z', Math.abs(range1.c0 - range1.zMax) < 1e-9 && Math.abs(range1.c1 + range1.zMin) < 1e-9,
    `c0=${range1.c0} zMax=${range1.zMax} c1=${range1.c1} -zMin=${-range1.zMin}`);
  const range2 = await page.evaluate(([lo, hi]) => {
    const sMax = document.getElementById('layer-slider');
    sMax.value = String(hi);
    syncLayerSlidersAndRender('max');
    const planes = GhostOverlay.meshes[0].material.clippingPlanes;
    return { c0: planes[0].constant, zMax: parsedLayers[hi].z };
  }, [LO, Math.min(layerCount - 1, HI + 10)]);
  rec('ghost: clip planes update when slider moves', Math.abs(range2.c0 - range2.zMax) < 1e-9, `c0=${range2.c0} zMax=${range2.zMax}`);
  rec('ghost: stays visible in range mode', await page.evaluate(() => GhostOverlay.meshes.every((m) => m.visible)));

  // G6: full mode clears clipping planes
  await click('#ghost-mode-full');
  await page.waitForTimeout(200);
  rec('ghost: full mode clears clip planes', await page.evaluate(() => GhostOverlay.meshes.every((m) => (m.material.clippingPlanes || []).length === 0)));

  // G7: beads visible through the ghost (visual proof)
  const beadVis = await page.evaluate(() => {
    let n = 0;
    if (typeof currentToolpathGroup !== 'undefined' && currentToolpathGroup) {
      currentToolpathGroup.traverse((o) => { if (o.isMesh && o.visible) {
        let p = o; while (p && p.visible) p = p.parent; if (!p) n++;
      } });
    }
    return n;
  });
  rec('ghost: bead meshes still visible under ghost overlay', beadVis > 0, `${beadVis} visible bead meshes`);
  await shot('ghost_full_beads_through.png');

  // G8: off hides the ghost again
  await click('#ghost-mode-off');
  await page.waitForTimeout(200);
  rec('ghost: off hides both meshes', await page.evaluate(() => GhostOverlay.meshes.every((m) => !m.visible)));

  // G9: mobile 390px — Display labels visible, no horizontal page overflow
  await page.setViewportSize({ width: 390, height: 844 });
  await page.waitForTimeout(600);
  const mobile = await page.evaluate(() => {
    const labels = Array.from(document.querySelectorAll('#card-display .toggle-chip span, #card-display .display-section-title, #card-display label, #ghost-mode-group .btn-mini'));
    const hidden = labels.filter((el) => {
      const cs = getComputedStyle(el);
      const r = el.getBoundingClientRect();
      return cs.display === 'none' || r.width === 0;
    }).map((el) => el.textContent.trim().slice(0, 24));
    const card = document.getElementById('card-display');
    return {
      hidden, labelCount: labels.length,
      pageOverflow: document.documentElement.scrollWidth > window.innerWidth + 1,
      pageScrollW: document.documentElement.scrollWidth,
      cardOverflow: card.scrollWidth > card.clientWidth + 1,
    };
  });
  rec('mobile: no horizontal page overflow at 390px', !mobile.pageOverflow, `scrollW=${mobile.pageScrollW} vs innerW=390`);
  rec('mobile: Display card never overflows itself', !mobile.cardOverflow);
  rec('mobile: all Display labels visible/readable (never display:none)', mobile.hidden.length === 0, `${mobile.labelCount} labels checked${mobile.hidden.length ? ' hidden=' + mobile.hidden.join('|') : ''}`);
  await shot('ghost_mobile_390.png');

  // G10: no page/console errors during the ghost run
  rec('no pageerror/console.error during ghost run', consoleErrors.length === 0, consoleErrors.slice(0, 3).join(' | '));

  await browser.close();

  const failed = results.filter((r) => !r.ok);
  console.log(`\n${results.length - failed.length}/${results.length} GHOST checks passed`);
  fs.writeFileSync(path.join(SHOTS, 'results.json'), JSON.stringify({ base: BASE, results, consoleErrors }, null, 2));
  process.exit(failed.length ? 1 : 0);
})().catch((e) => { console.error('HARNESS ERROR', e); process.exit(2); });
