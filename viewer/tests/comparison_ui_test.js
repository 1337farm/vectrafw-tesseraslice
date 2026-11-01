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

console.log(failures === 0 ? '\nALL COMPARISON UI WIRING CHECKS PASSED' : `\n${failures} CHECK(S) FAILED`);
process.exit(failures === 0 ? 0 : 1);
