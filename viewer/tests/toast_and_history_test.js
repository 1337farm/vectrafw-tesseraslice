'use strict';
// Regression pins for frame 20949.jpg:
//   1. #shot-toast is a fixed clickable body overlay (never inside #viewport-topbar),
//      with an explicit close button [data-shot-close] and action row.
//   2. #paf-text is vertically centered without forced 2-line min-height, strips
//      stray leading middle-dots from empty HUD segments ("· msaa=4x" -> "msaa=4x"),
//      and tapping #playback-active-feature opens a scrollable timestamped Action
//      History drawer with Copy all including the current pill status.
//
// Run: node viewer/tests/toast_and_history_test.js   (exit 0 = pass)
const fs = require('fs');
const path = require('path');

const html = fs.readFileSync(path.join(__dirname, '..', 'index.html'), 'utf8');
const native = fs.readFileSync(path.join(__dirname, '..', 'viewer_native.js'), 'utf8');

let failures = 0;
function check(name, cond) {
  if (cond) console.log('ok   - ' + name);
  else { console.error('FAIL - ' + name); failures++; }
}

// 1. #shot-toast floating overlay & dismissibility
const topbarIdx = html.indexOf('id="viewport-topbar"');
const sliderIdx = html.indexOf('id="vertical-layer-slider-container"');
const toastIdx = html.indexOf('id="shot-toast"');
check('#shot-toast is NOT inside #viewport-topbar',
  topbarIdx !== -1 && sliderIdx !== -1 && toastIdx > sliderIdx);
check('#shot-toast CSS is position:fixed and pointer-events:auto',
  /#shot-toast\s*\{[\s\S]*?position:\s*fixed;[\s\S]*?pointer-events:\s*auto;/.test(html));
check('shotSay renders an explicit [data-shot-close] button',
  native.includes('data-shot-close') && native.includes('hideShotToast'));
check('shotToastEl reparents static toast onto document.body if stale markup nests it',
  native.includes('d.parentNode !== document.body') && native.includes('document.body.appendChild(d)'));
check('saved toast renders a single-row .shot-toast-actions button row',
  native.includes('class="shot-toast-actions"') &&
  /#shot-toast\s+\.shot-toast-actions\s*\{[\s\S]*?flex-wrap:\s*nowrap;/.test(html));

// 2. #paf-text vertical centering & stray middle-dot fix
const pafCss = (html.match(/\n\s*#paf-text\s*\{[\s\S]*?\}/) || [''])[0];
check('#paf-text uses flex vertical centering',
  /display:\s*flex;/.test(pafCss) && /align-items:\s*center;/.test(pafCss));
check('#paf-text has no forced 2-line min-height',
  !/min-height:\s*2\.3em/.test(pafCss));
check('syncHud filters empty segments so "· msaa=4x" never has a stray leading dot',
  /hudText\.split\('·'\)\.slice\(2\)\.map\(function \(s\) \{ return s\.trim\(\); \}\)\.filter\(Boolean\)\.join\(' · '\)/.test(native));

// Verify the exact parsing logic against the real 20949.jpg HUD string
const sampleHud = 'layer 211/211 · t=100% ·  · msaa=4x';
const parsed = sampleHud.split('·').slice(2).map((s) => s.trim()).filter(Boolean).join(' · ');
check('HUD string "layer 211/211 · t=100% ·  · msaa=4x" parses cleanly to "msaa=4x"',
  parsed === 'msaa=4x');

// 3. Tappable scrollable Action History drawer with Copy all
check('action history ring buffer + timestamp formatter exist',
  native.includes('function recordAction(') && native.includes('function formatActionHistoryText('));
check('history overlay is scrollable and has Copy all + Close controls',
  native.includes('data-action-history-overlay') &&
  native.includes('overflow-y:auto') &&
  native.includes("copy.textContent = 'Copy all'") &&
  native.includes('copyTextWithFeedback(formatActionHistoryText(), historyCopyBtn)'));
check('wireActionHistory binds #playback-active-feature on DOMContentLoaded',
  native.includes('function wireActionHistory()') &&
  /DOMContentLoaded[\s\S]*wireActionHistory\(\)/.test(native));
check('Shots gallery link sits inside #viewport-height-tabs to the right of Shot',
  /id="viewport-height-tabs"[\s\S]*id="btn-shot-snapshot"[\s\S]*id="btn-shot-gallery"[^>]*href="\/shots\/"/.test(html));
check('viewer/index.html loads shared ./shots_copy.js and Copy id updates in place to Copied',
  html.includes('src="./shots_copy.js"') &&
  native.includes('>Copy id</button>') &&
  native.includes('window.__shotsCopyText(j.img)') &&
  native.includes('copyText(payload, cb)') &&
  native.includes("btn.textContent = 'Copied'"));
const verM = html.match(/viewer_native\.js\?v=(\d+)/);
check('script ref bumped past v=1115', !!verM && Number(verM[1]) > 1115);

if (failures) { console.error(failures + ' FAIL(s)'); process.exit(1); }
console.log('PASS: shot-toast overlay + centered status pill + scrollable action history (frame 20949.jpg)');
