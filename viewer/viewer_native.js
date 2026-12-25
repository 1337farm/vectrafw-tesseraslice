// viewer_native.js — self-written native viewer entry (CLAIM-955 cutover).
// Entry for the self-written native viewer (CLAIM-955 cutover).
// Supersedes the legacy stack (generated three.js bundle, tube shader,
// classic main viewer, bridge) with a DOM + WASM-only path.
// tools/watch_rebuild.py from crates/vectra-layer-viz). Zero external deps.
// Classic script, defer-loaded.
//
// The WASM pkg owns ALL rendering + camera + playback state. This file owns:
// DOM wiring (sliders/buttons/canvas), file fetch + .vir handoff, HUD text
// sync, loading badge, pointer gestures -> viz_camera_* + viz_render_now,
// rAF playback loop driving viz_tick, canvas resize, ?vir= autoload.
(function () {
  'use strict';

  var canvas = document.getElementById('webgl-canvas');
  var container = document.getElementById('viewport-container');
  var NATIVE_BUILD = 'native-1';

  function $(id) { return document.getElementById(id); }

  function showLoading(msg) {
    var clean = String(msg || 'Loading...').split('\n').join(' ').trim();
    var clean = String(msg || 'Loading...').split('\n').join(' ').trim();
    setText('paf-text', clean);
    recordAction(clean);
  }
  function hideLoading() { /* badge text restored by HUD sync below */ }
  window.showLoading = showLoading;

  // --- error badge + popup overlay (CLAIM-990/991): the badge keeps a short
  // status, the dot goes red, and tapping the badge opens an overlay card with
  // the full text + a Copy button (the clipboard API needs a secure context,
  // so Copy falls back to textarea+execCommand — the exact situation producing
  // these errors). Tapping outside the card or Close dismisses; a later
  // successful model load clears the error state.
  var lastErrorShort = null, lastErrorFull = null, errorToggleWired = false;
  var errorOverlay = null, errorOverlayBody = null, errorCopyBtn = null;
  var errorRemedy = null, errorCopyFlagBtn = null, errorCopySiteBtn = null;
  // CLAIM-992: chrome:// links cannot be opened from a web page (Chrome blocks
  // them), so the insecure-origin remedy offers COPYABLE addresses instead:
  // the flag page address + this page's own origin, with paste steps.
  var INSECURE_FLAG_PAGE = 'chrome://flags/#unsafely-treat-insecure-origin-as-secure';
  function ensureErrorOverlay() {
    if (errorOverlay) return errorOverlay;
    var ov = document.createElement('div');
    ov.id = 'native-error-overlay';
    ov.style.cssText = 'position:fixed;top:0;left:0;right:0;bottom:0;z-index:9999;display:none;align-items:center;justify-content:center;background:rgba(0,0,0,0.65);padding:16px;box-sizing:border-box;';
    var card = document.createElement('div');
    card.style.cssText = 'background:#1a1e2d;border:1px solid #ff5555;border-radius:10px;width:92vw;max-width:560px;max-height:70vh;display:flex;flex-direction:column;overflow:hidden;';
    var head = document.createElement('div');
    head.style.cssText = 'padding:10px 14px;font-weight:700;color:#ff5555;border-bottom:1px solid #252b3d;';
    head.textContent = 'Error details';
    var body = document.createElement('div');
    body.style.cssText = 'padding:12px 14px;color:#e6edf3;font-size:13px;line-height:1.5;overflow:auto;';
    // CLAIM-994: one shared scroll region — the error text and the remedy
    // (numbered steps + copy buttons) live together inside the scrollable
    // body, so there is no split fixed/scroll layout to fight on a phone.
    var errText = document.createElement('div');
    errText.style.cssText = 'white-space:pre-wrap;word-break:break-word;';
    body.appendChild(errText);
    var remedy = document.createElement('div');
    remedy.style.cssText = 'display:none;margin-top:10px;padding-top:10px;border-top:1px solid #252b3d;';
    var stepsTitle = document.createElement('div');
    stepsTitle.style.cssText = 'font-weight:700;margin-bottom:6px;';
    stepsTitle.textContent = 'Fix (on this phone):';
    remedy.appendChild(stepsTitle);
    var steps = document.createElement('ol');
    steps.style.cssText = 'margin:0 0 4px;padding-left:20px;';
    var stepTexts = [
      'Tap "Copy flag page address" below, then paste it into Chrome\'s address bar. (Chrome blocks pages from linking to chrome:// directly.)',
      'On the flags page, set "Insecure origins treated as secure" to Enabled.',
      'Paste the site address below into its textbox and tap Relaunch.'
    ];
    var stepsFrag = document.createDocumentFragment();
    for (var si = 0; si < stepTexts.length; si++) {
      var li = document.createElement('li');
      li.style.cssText = 'margin-bottom:4px;';
      li.textContent = stepTexts[si];
      stepsFrag.appendChild(li);
    }
    steps.appendChild(stepsFrag);
    remedy.appendChild(steps);
    var remedyRow = document.createElement('div');
    remedyRow.style.cssText = 'display:flex;gap:8px;margin-top:8px;';
    var copyFlag = document.createElement('button');
    copyFlag.textContent = 'Copy flag page address';
    copyFlag.style.cssText = 'flex:1;padding:8px;border-radius:6px;border:1px solid #00d26a;background:transparent;color:#00d26a;font-weight:700;cursor:pointer;';
    copyFlag.addEventListener('click', function (e) {
      try { if (e && e.stopPropagation) e.stopPropagation(); } catch (_) {}
      // CLAIM-994: copy-only (the CLAIM-993 window.open is dropped — the
      // address lands on the clipboard, the numbered steps cover the paste).
      copyTextWithFeedback(INSECURE_FLAG_PAGE, copyFlag);
    });
    var copySite = document.createElement('button');
    copySite.textContent = 'Copy site address';
    copySite.style.cssText = 'flex:1;padding:8px;border-radius:6px;border:1px solid #00d26a;background:transparent;color:#00d26a;font-weight:700;cursor:pointer;';
    copySite.addEventListener('click', function (e) {
      try { if (e && e.stopPropagation) e.stopPropagation(); } catch (_) {}
      var origin = '';
      try { origin = window.location ? window.location.origin : ''; } catch (_) {}
      copyTextWithFeedback(origin, copySite);
    });
    remedyRow.appendChild(copyFlag);
    remedyRow.appendChild(copySite);
    remedy.appendChild(remedyRow);
    body.appendChild(remedy);
    var row = document.createElement('div');
    row.style.cssText = 'display:flex;gap:8px;padding:10px 14px;border-top:1px solid #252b3d;';
    var copy = document.createElement('button');
    copy.textContent = 'Copy';
    copy.style.cssText = 'flex:1;padding:8px;border-radius:6px;border:1px solid #00d26a;background:transparent;color:#00d26a;font-weight:700;cursor:pointer;';
    copy.addEventListener('click', function (e) {
      try { if (e && e.stopPropagation) e.stopPropagation(); } catch (_) {}
      copyErrorText(lastErrorFull || '');
    });
    var close = document.createElement('button');
    close.textContent = 'Close';
    close.style.cssText = 'flex:1;padding:8px;border-radius:6px;border:1px solid #252b3d;background:#141722;color:#e6edf3;cursor:pointer;';
    close.addEventListener('click', function (e) {
      try { if (e && e.stopPropagation) e.stopPropagation(); } catch (_) {}
      closeErrorOverlay();
    });
    row.appendChild(copy);
    row.appendChild(close);
    card.appendChild(head);
    card.appendChild(body);
    card.appendChild(row);
    ov.appendChild(card);
    ov.addEventListener('click', function (e) {
      if (e && e.target === ov) closeErrorOverlay();
    });
    document.body.appendChild(ov);
    errorOverlay = ov; errorOverlayBody = errText; errorCopyBtn = copy;
    errorRemedy = remedy; errorCopyFlagBtn = copyFlag; errorCopySiteBtn = copySite;
    return ov;
  }
  function openErrorOverlay() {
    if (!lastErrorFull) return;
    var ov = ensureErrorOverlay();
    if (errorOverlayBody) errorOverlayBody.textContent = lastErrorFull;
    if (errorCopyBtn) errorCopyBtn.textContent = 'Copy';
    var insecure = false;
    try { insecure = /not a secure context/i.test(String(lastErrorFull)); } catch (_) {}
    if (errorRemedy) errorRemedy.style.display = insecure ? 'block' : 'none';
    if (errorCopyFlagBtn) errorCopyFlagBtn.textContent = 'Copy flag page address';
    if (errorCopySiteBtn) errorCopySiteBtn.textContent = 'Copy site address';
    ov.style.display = 'flex';
  }
  function closeErrorOverlay() {
    if (errorOverlay) errorOverlay.style.display = 'none';
  }
  function copyTextWithFeedback(text, btn) {
    function done(ok) {
      try { if (btn) btn.textContent = ok ? 'Copied' : 'Copy failed'; } catch (_) {}
    }
    function fallback() {
      var ok = false;
      try {
        var ta = document.createElement('textarea');
        ta.value = String(text);
        ta.style.cssText = 'position:fixed;opacity:0;';
        document.body.appendChild(ta);
        ta.select();
        try { ok = document.execCommand('copy'); } catch (_) { ok = false; }
        document.body.removeChild(ta);
      } catch (_) { ok = false; }
      done(ok);
    }
    try {
      if (navigator.clipboard && navigator.clipboard.writeText) {
        navigator.clipboard.writeText(String(text)).then(function () { done(true); }, fallback);
      } else fallback();
    } catch (_) { fallback(); }
  }
  function copyErrorText(text) { copyTextWithFeedback(text, errorCopyBtn); }
  function showError(shortMsg, fullMsg) {
    lastErrorShort = String(shortMsg || 'Error');
    lastErrorFull = String(fullMsg || lastErrorShort);
    recordAction('ERROR: ' + lastErrorFull);
    var el = $('paf-text');
    if (el) {
      // CLAIM-1147 note: error path bypasses the setText cache on purpose.
      // Errors are cold (never the pointermove hot path) and must always
      // repaint even when the short label repeats the previous badge text.
      el.textContent = lastErrorShort;
      try { setText._c['paf-text'] = lastErrorShort; } catch (_) {}
      el.style.cursor = 'pointer';
      el.title = lastErrorFull;
      if (!errorToggleWired) {
        errorToggleWired = true;
        el.addEventListener('click', openErrorOverlay);
      }
    }
    try {
      window.__statusError = true;
      var dot = $('paf-dot');
      if (dot) dot.style.background = '#ff5555';
    } catch (_) {}
  }

  // --- Action / status history drawer (tappable bottom status pill) ---
  var actionHistory = [];
  var historyOverlay = null, historyOverlayBody = null, historyCopyBtn = null;
  function formatActionTime(d) {
    function pad2(n) { return (n < 10 ? '0' : '') + n; }
    function pad3(n) { return (n < 10 ? '00' : n < 100 ? '0' : '') + n; }
    return pad2(d.getHours()) + ':' + pad2(d.getMinutes()) + ':' + pad2(d.getSeconds()) + '.' + pad3(d.getMilliseconds());
  }
  function recordAction(text) {
    try {
      var clean = String(text || '').replace(/\s+/g, ' ').trim();
      if (!clean) return;
      if (actionHistory.length > 0 && actionHistory[actionHistory.length - 1].text === clean) return;
      var now = new Date();
      actionHistory.push({ ms: now.getTime(), ts: formatActionTime(now), text: clean });
      if (actionHistory.length > 200) actionHistory.shift();
    } catch (_) {}
  }
  function getActionHistoryRows() {
    var rows = actionHistory.slice();
    try {
      var el = $('paf-text');
      var cur = el ? String(el.textContent || '').replace(/\s+/g, ' ').trim() : '';
      if (cur && (rows.length === 0 || rows[rows.length - 1].text !== cur)) {
        var now = new Date();
        rows.push({ ms: now.getTime(), ts: formatActionTime(now), text: cur });
      }
    } catch (_) {}
    try {
      var tel = window.Telemetry && window.Telemetry.entries;
      if (Array.isArray(tel)) {
        for (var i = 0; i < tel.length; i++) {
          var e = tel[i];
          if (!e || !e.message) continue;
          var lvl = String(e.level || 'info').toUpperCase();
          var ts = e.ms ? formatActionTime(new Date(e.ms)) : String(e.ts || '');
          rows.push({ ms: e.ms || 0, ts: ts, text: lvl + ': ' + e.message });
        }
      }
    } catch (_) {}
    rows.sort(function (a, b) { return (a.ms || 0) - (b.ms || 0); });
    return rows;
  }
  function formatActionHistoryText() {
    var rows = getActionHistoryRows();
    if (!rows.length) return '(no actions recorded yet)';
    return rows.map(function (r) { return '[' + r.ts + '] ' + r.text; }).join('\n');
  }
  function ensureHistoryOverlay() {
    if (historyOverlay) return historyOverlay;
    var ov = document.createElement('div');
    ov.setAttribute('data-action-history-overlay', '1');
    ov.style.cssText = 'position:fixed;inset:0;z-index:10060;background:rgba(5,7,11,0.78);display:none;align-items:center;justify-content:center;padding:16px;';
    var card = document.createElement('div');
    card.style.cssText = 'max-width:560px;width:100%;max-height:80vh;display:flex;flex-direction:column;background:#141722;border:1px solid #2b3448;border-radius:10px;color:#e6edf3;font-family:system-ui,-apple-system,sans-serif;box-shadow:0 12px 40px rgba(0,0,0,0.65);overflow:hidden;';
    var head = document.createElement('div');
    head.style.cssText = 'padding:10px 14px;border-bottom:1px solid #252b3d;display:flex;align-items:center;justify-content:space-between;font-weight:700;font-size:13px;color:#8be9fd;';
    var title = document.createElement('span');
    title.textContent = 'Action History & System Activity';
    var xbtn = document.createElement('button');
    xbtn.type = 'button';
    xbtn.textContent = '\u00D7';
    xbtn.setAttribute('aria-label', 'Close');
    xbtn.style.cssText = 'background:transparent;border:none;color:#c9d1d9;font-size:18px;line-height:1;cursor:pointer;padding:2px 6px;';
    xbtn.addEventListener('click', function (e) {
      try { if (e && e.stopPropagation) e.stopPropagation(); } catch (_) {}
      closeHistoryOverlay();
    });
    head.appendChild(title);
    head.appendChild(xbtn);
    var body = document.createElement('pre');
    body.style.cssText = 'margin:0;padding:12px 14px;overflow-y:auto;-webkit-overflow-scrolling:touch;flex:1;min-height:120px;white-space:pre-wrap;word-break:break-word;font-family:ui-monospace,monospace;font-size:12px;line-height:1.5;color:#dbe4f0;user-select:text;';
    var row = document.createElement('div');
    row.style.cssText = 'display:flex;gap:8px;padding:10px 14px;border-top:1px solid #252b3d;';
    var copy = document.createElement('button');
    copy.type = 'button';
    copy.textContent = 'Copy all';
    copy.style.cssText = 'flex:1;padding:8px;border-radius:6px;border:1px solid #00d26a;background:transparent;color:#00d26a;font-weight:700;cursor:pointer;';
    copy.addEventListener('click', function (e) {
      try { if (e && e.stopPropagation) e.stopPropagation(); } catch (_) {}
      copyTextWithFeedback(formatActionHistoryText(), historyCopyBtn);
    });
    var close = document.createElement('button');
    close.type = 'button';
    close.textContent = 'Close';
    close.style.cssText = 'flex:1;padding:8px;border-radius:6px;border:1px solid #252b3d;background:#141722;color:#e6edf3;cursor:pointer;';
    close.addEventListener('click', function (e) {
      try { if (e && e.stopPropagation) e.stopPropagation(); } catch (_) {}
      closeHistoryOverlay();
    });
    row.appendChild(copy);
    row.appendChild(close);
    card.appendChild(head);
    card.appendChild(body);
    card.appendChild(row);
    ov.appendChild(card);
    ov.addEventListener('click', function (e) {
      if (e && e.target === ov) closeHistoryOverlay();
    });
    document.body.appendChild(ov);
    historyOverlay = ov;
    historyOverlayBody = body;
    historyCopyBtn = copy;
    return ov;
  }
  function openHistoryOverlay(highlightText) {
    var ov = ensureHistoryOverlay();
    var targetEl = null;
    if (historyOverlayBody) {
      var rows = getActionHistoryRows();
      historyOverlayBody.textContent = '';
      if (!rows.length) {
        historyOverlayBody.textContent = '(no actions recorded yet)';
      } else {
        var needle = String(highlightText || '').replace(/\s+/g, ' ').trim();
        var matchIdx = rows.length - 1;
        if (needle) {
          for (var i = rows.length - 1; i >= 0; i--) {
            if (rows[i].text.indexOf(needle) !== -1) { matchIdx = i; break; }
          }
        }
        var histPool = historyOverlayBody.__rowPool || (historyOverlayBody.__rowPool = []);
        var histFrag = document.createDocumentFragment();
        for (var j = 0; j < rows.length; j++) {
          var line = histPool[j];
          if (!line) {
            line = document.createElement('div');
            histPool.push(line);
          }
          line.textContent = '[' + rows[j].ts + '] ' + rows[j].text;
          line.style.cssText = 'padding:2px 6px;border-radius:4px;border-left:3px solid transparent;';
          if (j === matchIdx) {
            line.style.background = 'rgba(0,210,106,0.18)';
            line.style.borderLeftColor = '#00d26a';
            line.style.color = '#ffffff';
            targetEl = line;
          }
          histFrag.appendChild(line);
        }
        historyOverlayBody.appendChild(histFrag);
      }
    }
    if (historyCopyBtn) historyCopyBtn.textContent = 'Copy all';
    ov.style.display = 'flex';
    if (targetEl && typeof targetEl.scrollIntoView === 'function') {
      try { targetEl.scrollIntoView({ block: 'center' }); } catch (_) {
        try { historyOverlayBody.scrollTop = historyOverlayBody.scrollHeight; } catch (__) {}
      }
    } else if (historyOverlayBody) {
      try { historyOverlayBody.scrollTop = historyOverlayBody.scrollHeight; } catch (_) {}
    }
  }
  function closeHistoryOverlay() {
    if (historyOverlay) historyOverlay.style.display = 'none';
  }
  var pafCollapseTimer = null;
  function pokeStatusToast() {
    try {
      var pill = $('playback-active-feature');
      if (!pill) return;
      pill.classList.remove('toast-collapsed');
      if (pafCollapseTimer) clearTimeout(pafCollapseTimer);
      if (window.__statusError) return;
      pafCollapseTimer = setTimeout(function () {
        if (!window.__statusError) {
          var p = $('playback-active-feature');
          if (p) p.classList.add('toast-collapsed');
        }
      }, 4000);
    } catch (_) {}
  }
  function wireActionHistory() {
    var pill = $('playback-active-feature');
    if (!pill || pill.__historyWired) return;
    pill.__historyWired = true;
    pill.title = 'Tap to view action history & system activity';
    pill.addEventListener('click', function (e) {
      if (window.__statusError && lastErrorFull) {
        openErrorOverlay();
        return;
      }
      if (e && e.stopPropagation) e.stopPropagation();
      pokeStatusToast();
      var txtEl = $('paf-text');
      openHistoryOverlay(txtEl ? txtEl.textContent : '');
    });
    try {
      var txt = $('paf-text');
      if (txt && typeof MutationObserver !== 'undefined') {
        new MutationObserver(function () { pokeStatusToast(); })
          .observe(txt, { childList: true, characterData: true, subtree: true });
      }
    } catch (_) {}
    pokeStatusToast();
  }
  function clearError() {
    lastErrorShort = null; lastErrorFull = null;
    closeErrorOverlay();
    try {
      window.__statusError = false;
      var dot = $('paf-dot');
      if (dot) dot.style.background = '#50fa7b';
      var el = $('paf-text');
      if (el) { el.style.cursor = ''; el.title = ''; }
    } catch (_) {}
  }

  function sliceBadgeText(name) {
    return 'slicing\n' + String(name || '').replace(/\s*\(server default\)$/i, '').replace(/\.stl$/i, '');
  }
  window.sliceBadgeText = sliceBadgeText;

  // --- module state (no THREE, no scene graph: WASM owns pixels) ---
  var W = null;            // wasm pkg exports
  var ready = false;       // viz_init_gpu resolved
  var booted = false;      // first model loaded
  // BROKEN-1125: cold-start stamps (ms, performance.now). t0 falls at
  // DOMContentLoaded; first-frame/model-ready pings are one-shot
  // error-level so the phone's bring-up split lands in client.log.
  var coldT0 = 0, coldGpuMs = -1, coldFetchMs = -1, veilHidden = false;
  var playing = false;
  var speed = 1.0;
  var looping = false;
  var playTimer = 0;
  function stopPlayTimer() {
    if (playTimer) { clearTimeout(playTimer); playTimer = 0; }
  }
  var lastT = 0;
  var curLayer = 0, curLayerMin = 0, maxLayer = 0, curIntra1000 = 1000, lastLayerZ = '0.00';
  // CLAIM-1009: last box sent to WASM (wireResize dedups identical sends to
  // avoid the wasm round-trip). Hoisted so a viewport-mode switch can reset
  // it — otherwise the observer path can shadow the new box with a stale
  // "already sent" verdict and strand the canvas at the old size.
  var lastSentW = 0, lastSentH = 0;
  var lastFileName = 'benchy.vir';

  function sizeCanvas() {
    var w = (container && container.clientWidth) || window.innerWidth || 800;
    var h = (container && container.clientHeight) || 400;
    w = Math.max(1, w); h = Math.max(1, h);
    // Full-density backing store: CSS pixels * DPR (capped at 2 — phones
    // report 3x but the extra MSAA-resolve cost buys nothing visible on a
    // 360px-wide canvas). The canvas is out-of-flow with width/height 100%,
    // so the backing store never feeds layout; viz_resize gets physical
    // pixels and the browser stops upscaling a 1x buffer (the old softness).
    var dpr = Math.min(window.devicePixelRatio || 1, 1.5);
    var pw = Math.max(1, Math.round(w * dpr)), ph = Math.max(1, Math.round(h * dpr));
    // CLAIM-1013: writing canvas.width/height resets the GL drawing buffer,
    // so only write when the box actually changed. The old unconditional
    // write cleared the buffer on every RO fire and every converge poll step,
    // forcing a repaint-every-step regime: on phones each write plus the
    // viz_resize surface reconfigure restressed the mobile GPU mid-transition
    // (RO-loop error bursts in client.log) and wedged full->split at a stale
    // size. Unchanged box => untouched buffer => no repaint owed.
    if (canvas && (canvas.width !== pw || canvas.height !== ph)) { canvas.width = pw; canvas.height = ph; }
    return { w: pw, h: ph, cssW: w, cssH: h };
  }

  // TEMP CLAIM-1113 diag (revert before close): one-shot error-level pings
  // so phone render state lands in target/logs/client.log (only
  // console.error/warn + Telemetry error-level POST to /api/log).
  // Reports backing store vs CSS box, computed style, what covers the
  // canvas center, gpu presence, and the Rust HUD text.
  var dbg3dSent = {};
  function dbg3dPing(tag) {
    try {
      if (dbg3dSent[tag]) return; dbg3dSent[tag] = 1;
      var cw = (canvas && canvas.width) || -1, ch = (canvas && canvas.height) || -1;
      var bw = (container && container.clientWidth) || -1, bh = (container && container.clientHeight) || -1;
      var cs = ''; try { var c = window.getComputedStyle(canvas); cs = c.display + '/' + c.position + '/' + c.width + 'x' + c.height; } catch (_) {}
      var hit = ''; try { var r = canvas.getBoundingClientRect(); var el = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2); hit = el ? ((el.id || el.tagName) + '.' + String(el.className || '')) : 'none'; } catch (e) { hit = 'efp-err'; }
      var hud = '?'; try { hud = (W && W.viz_hud_text) ? String(W.viz_hud_text()).slice(0, 120) : '?'; } catch (e) { hud = 'hud-err'; }
      console.error('native: dbg3d-1113 ' + tag + ' canvas=' + cw + 'x' + ch + ' box=' + bw + 'x' + bh + ' css=' + cs + ' hit=' + hit + ' gpu=' + ((navigator && navigator.gpu) ? 1 : 0) + ' dpr=' + (window.devicePixelRatio || 1) + ' maxLayer=' + maxLayer + ' hud=' + hud);
    } catch (_) {}
  }

  function setText(id, v) {
    // CLAIM-1147: skip unchanged writes. syncHud runs inside every renderNow
    // (i.e. every pointermove), and a dozen redundant textContent stores per
    // touch event keeps the style engine re-validating for zero visual delta.
    if (setText._c === undefined) setText._c = {};
    if (setText._c[id] === v) return;
    setText._c[id] = v;
    var el = $(id); if (el) el.textContent = v;
  }
  function syncVerticalLayerBar(activeThumb) {
    var cap = Math.max(0, maxLayer | 0);
    var hi = Math.max(0, Math.min(cap, curLayer | 0));
    var lo = Math.max(0, Math.min(hi, curLayerMin | 0));
    var vs = $('v-layer-slider'), vmin = $('v-layer-min-slider');
    if (vs) { vs.max = String(cap); vs.value = String(hi); }
    if (vmin) { vmin.max = String(cap); vmin.value = String(lo); }
    setText('v-layer-top-label', String(hi));
    setText('v-layer-bot-label', String(lo));
    var botLbl = $('v-layer-bot-label');
    if (botLbl) botLbl.classList.toggle('at-zero', lo === 0);
    var tipText = lo > 0
      ? ('L: ' + lo + '–' + hi + ' / ' + cap + ' · ' + lastLayerZ + 'mm')
      : ('L: ' + hi + ' / ' + cap + ' · ' + lastLayerZ + 'mm');
    setText('v-layer-tooltip', tipText);
    var fHi = cap > 0 ? (hi / cap) : 1;
    var fLo = cap > 0 ? (lo / cap) : 0;
    var inset = 8; // px rail padding at top and bottom
    var thumbMax = $('v-layer-thumb-max'), thumbMin = $('v-layer-thumb-min'), fill = $('v-layer-range-fill');
    if (thumbMax) {
      thumbMax.style.bottom = 'calc(' + inset + 'px + ' + (fHi * 100).toFixed(3) + '% - ' + (fHi * inset * 2).toFixed(3) + 'px)';
      thumbMax.setAttribute('aria-valuemax', String(cap));
      thumbMax.setAttribute('aria-valuenow', String(hi));
    }
    if (thumbMin) {
      thumbMin.style.bottom = 'calc(' + inset + 'px + ' + (fLo * 100).toFixed(3) + '% - ' + (fLo * inset * 2).toFixed(3) + 'px)';
      thumbMin.setAttribute('aria-valuemax', String(cap));
      thumbMin.setAttribute('aria-valuenow', String(lo));
    }
    if (fill) {
      var span = Math.max(0, fHi - fLo);
      fill.style.bottom = 'calc(' + inset + 'px + ' + (fLo * 100).toFixed(3) + '% - ' + (fLo * inset * 2).toFixed(3) + 'px)';
      fill.style.height = 'calc(' + (span * 100).toFixed(3) + '% - ' + (span * inset * 2).toFixed(3) + 'px)';
    }
    var tip = $('v-layer-tooltip');
    if (tip) {
      var fTip = activeThumb === 'min' ? fLo : fHi;
      tip.style.bottom = 'calc(24px + ' + (fTip * 100).toFixed(2) + '% - ' + (fTip * 48).toFixed(2) + 'px)';
    }
  }

  function setSliderMax(v) {
    var cap = Math.max(0, v | 0);
    var vs = $('v-layer-slider'), vmin = $('v-layer-min-slider');
    if (vs) { vs.max = String(cap); }
    if (vmin) { vmin.max = String(cap); }
    syncVerticalLayerBar();
  }

  // HUD format from Rust: "layer N/M · t=P% · OW (..)->(..) @z"
  var lastHudText = '';
  function syncHud(hudText) {
    // Camera-only frames emit identical HUD text; skip regexes and DOM writes.
    if (!hudText || hudText === lastHudText) return;
    lastHudText = hudText;
    var zm = /@([\d.]+)/.exec(hudText);
    if (zm) lastLayerZ = zm[1];
    var m = /layer (\d+)\/(\d+) · t=(\d+)%/.exec(hudText);
    if (m) {
      curLayer = parseInt(m[1], 10) - 1; maxLayer = parseInt(m[2], 10) - 1;
      if (curLayerMin > curLayer) curLayerMin = Math.max(0, curLayer);
      var tPct = parseInt(m[3], 10) || 0;
      curIntra1000 = Math.round(tPct * 10);
      var pe = $('play-progress-display');
      if (pe) setText('play-progress-display', tPct + '%');
      syncVerticalLayerBar();
      var intra = $('intralayer-slider');
      if (intra) intra.value = String(curIntra1000);
    }
    // role line -> feature HUD ("OW (a,b)->(c,d) @z" without stray leading dot or redundant msaa=Nx tag)
    var feat = $('hud-active-feature'), paf = $('paf-text'), nozzle = $('hud-nozzle-pos');
    var line = hudText.split('·').slice(2).map(function (s) { return s.trim(); }).filter(Boolean).join(' · ');
    var cleanLine = line.split('·').map(function (s) { return s.trim(); }).filter(function (s) {
      return s && !/^msaa=\d+x$/i.test(s);
    }).join(' · ');
    if (feat) {
      if (cleanLine) setText('hud-active-feature', cleanLine);
      else if (line && !isRenderMode()) setText('hud-active-feature', 'Idle');
    }
    if (paf && !window.__statusOverride && cleanLine) {
      setText('paf-text', cleanLine);
      recordAction(cleanLine);
    }
    if (nozzle && line) {
      var mm = /\((-?[\d.]+),(-?[\d.]+)\)->\((-?[\d.]+),(-?[\d.]+)\) @(-?[\d.]+)/.exec(line);
      // Ø0.4 restores the collar-engraving size callout the tube-instanced
      // nozzle cannot carry as geometry; must match 2*TIP_RADIUS_MM in
      // crates/vectra-layer-viz/src/nozzle.rs.
      if (mm) setText('hud-nozzle-pos', 'Ø0.4 · X: ' + mm[3] + ' Y: ' + mm[4] + ' Z: ' + mm[5] + ' mm');
    }
  }

  var lastRenderErr = '';
  var lastCpuMs = 0;
  var lastBucketGpuMs = 0;
  // Measured display/compositor refresh rate (Hz), discovered dynamically via
  // zero-draw rAF probes and promoted upward when LTPO ramps (e.g. 60 -> 90/120 Hz).
  // Kept above FPS_WINDOW_MS so fps_meter_test.js's isolated vm sandbox sees 0.
  var detectedHz = 0;
  var activePointers = 0;
  var inertiaActive = false;
  var gestureTimer = 0;
  var gestureDirty = false;
  var hasRawPointer = (typeof window !== 'undefined' && 'onpointerrawupdate' in window);
  var lastActivityMs = 0;
  var lastActiveRafMs = 0;
  var activeRafDeltas = [];
  var probeDelayTimer = 0;
  var qualitySettleTimer = 0;
  var perfState = { tier: 0, slowStreak: 0, fastStreak: 0, lastChangeMs: 0, upCooldownMs: 900 };
  var PERF_TIER_LABELS = ['Full', 'Fast (Q1)', 'Lite (Q2)', '68% (Q3)'];
  function updatePerfLabel() {
    var hzStr = detectedHz > 0 ? (detectedHz + ' Hz') : 'measuring\u2026';
    var fallback = hzStr + ' \u00B7 ' + (PERF_TIER_LABELS[perfState.tier] || 'Full');
    try {
      if (W && ready && W.viz_perf_hud) {
        var s = W.viz_perf_hud(detectedHz || 0);
        if (s) { setText('hud-perf', s); return; }
      }
    } catch (_) {}
    setText('hud-perf', fallback);
  }
  function isGpuBusy(now) {
    try { return !!(W && ready && W.viz_gpu_busy && W.viz_gpu_busy(now || performance.now())); } catch (_) { return false; }
  }
  function anchorVsync(ts, now) {
    try { if (W && ready && W.viz_anchor_vsync) W.viz_anchor_vsync(ts || 0, now || performance.now(), detectedHz || 60); } catch (_) {}
  }
  function applyDetectedHz(hz) {
    if (!hz || hz === detectedHz) return;
    detectedHz = hz;
    updatePerfLabel();
    updateFpsLabel();
    TelemetryLog('info', 'perf: display ' + hz + ' Hz (budget ' + (1000 / hz).toFixed(1) + 'ms)');
  }
  function setPerfTier(tier) {
    var next = Math.max(0, Math.min(3, tier | 0));
    if (perfState.tier === next) return false;
    perfState.tier = next;
    lastBucketGpuMs = 0;
    try { if (W && ready && W.viz_set_perf_tier) W.viz_set_perf_tier(next); } catch (_) {}
    updatePerfLabel();
    return true;
  }
  function cancelQualitySettle() {
    if (qualitySettleTimer) { clearTimeout(qualitySettleTimer); qualitySettleTimer = 0; }
  }
  function restoreFullQuality(repaint) {
    cancelQualitySettle();
    perfState.slowStreak = 0;
    perfState.fastStreak = 0;
    if (setPerfTier(0) && repaint && W && ready) renderNow();
  }
  function scheduleQualitySettle() {
    cancelQualitySettle();
    if (perfState.tier === 0 || playing || inertiaActive || activePointers > 0) return;
    if (typeof setTimeout !== 'function') return;
    qualitySettleTimer = setTimeout(function () {
      qualitySettleTimer = 0;
      if (perfState.tier > 0 && !playing && !inertiaActive && activePointers === 0) {
        restoreFullQuality(true);
      }
    }, 140);
  }
  function resetPerfStream() {
    lastActiveRafMs = 0;
    lastBucketGpuMs = 0;
    perfState.slowStreak = 0;
    perfState.fastStreak = 0;
  }
  function cancelGestureRender() {
    if (gestureTimer) { clearTimeout(gestureTimer); gestureTimer = 0; }
    gestureDirty = false;
  }
  function recordPerfSample(now, cpuMs, continuous, fromRaf) {
    lastActivityMs = now;
    if (!continuous) return;
    var activeMotion = playing || inertiaActive || activePointers > 0;
    var maxGap = activeMotion ? 500 : 120;
    if (lastActiveRafMs > 0) {
      var dt = now - lastActiveRafMs;
      if (dt > 0.5 && dt <= maxGap) {
        if (fromRaf !== false && dt > 2.5 && dt <= 45) {
          activeRafDeltas.push(dt);
          if (activeRafDeltas.length > 24) activeRafDeltas.shift();
          if (activeRafDeltas.length >= 10 && (activeRafDeltas.length & 3) === 0) {
            var est = estimateRefreshHz(activeRafDeltas);
            if (est > detectedHz) applyDetectedHz(est);
          }
        }
        // Slicer view stays at pure Full quality (Tier 0) during touch-drag, inertia,
        // and playback so rotating never shifts GTAO or shading. Render mode caps
        // automatic degradation at Tier 1 (full-res 4x MSAA + identical 16-tap PCSS).
        // During manual pointer drag (not playback/inertia), `dt` reflects finger speed
        // rather than GPU lag, so pace against actual frame work (`cpuMs`) when moving slowly.
        if (!isRenderMode() && !playing && activePointers === 0) {
          perfState.slowStreak = 0;
          perfState.fastStreak = 0;
          if (perfState.tier !== 0) setPerfTier(0);
        } else {
          var target = Math.min(detectedHz || 60, 60);
          var manualDrag = activePointers > 0 && !playing && !inertiaActive;
          var sampleDt = manualDrag ? Math.min(dt, Math.max(cpuMs, 1000 / target)) : dt;
          var res = stepPerfTier(perfState, sampleDt, cpuMs, target, now);
          var nextTier = Math.min(res.tier, 1);
          perfState.slowStreak = res.slowStreak;
          perfState.fastStreak = res.fastStreak;
          perfState.lastChangeMs = res.lastChangeMs;
          perfState.upCooldownMs = res.upCooldownMs;
          if (nextTier !== perfState.tier) setPerfTier(nextTier);
        }
      } else if (dt > maxGap) {
        perfState.slowStreak = 0;
        perfState.fastStreak = 0;
      }
    }
    lastActiveRafMs = now;
  }
  function flushGestureFrame(now, fromRaf) {
    if (gestureTimer) { clearTimeout(gestureTimer); gestureTimer = 0; }
    gestureDirty = false;
    if (!W || !ready || playing) return;
    try { if (W.viz_mark_next_gesture) W.viz_mark_next_gesture(); } catch (_) {}
    renderNow();
    var tNow = now || performance.now();
    recordPerfSample(tNow, Math.max(lastCpuMs, lastBucketGpuMs), true, !!fromRaf);
    if (activePointers === 0 && !inertiaActive) scheduleQualitySettle();
  }
  function onGestureTimer() {
    gestureTimer = 0;
    if (playing || !W || !ready || !gestureDirty) return;
    var now = performance.now();
    var delay = W.viz_plan_gesture
      ? W.viz_plan_gesture(now, detectedHz || 60, false, hasRawPointer)
      : 0;
    if (delay === 0) {
      flushGestureFrame(now, false);
    } else if (delay > 0 && typeof setTimeout === 'function') {
      gestureTimer = setTimeout(onGestureTimer, delay);
    } else if (delay === -1) {
      // Zero-rAF mode never refreshes viz_anchor_vsync, so WAIT_RAF (-1) must
      // flush immediately when the GPU is idle instead of looping on setTimeout.
      if (!isGpuBusy(now)) {
        flushGestureFrame(now, false);
      } else if (typeof setTimeout === 'function') {
        gestureTimer = setTimeout(function () { gestureTimer = 0; if (gestureDirty && !playing && W && ready) flushGestureFrame(performance.now(), false); }, 120);
      }
    } else if (delay === -2 && typeof setTimeout === 'function') {
      gestureTimer = setTimeout(function () { gestureTimer = 0; if (gestureDirty && !playing && W && ready) flushGestureFrame(performance.now(), false); }, 120);
    }
  }
  var gpuDoneQueued = 0;
  function onGpuDone(seq) {
    if (!W || !ready || !W.viz_on_gpu_done) return;
    var s = seq >>> 0;
    // Defer out of the WebGPU/WASM callback stack so calling viz_on_gpu_done or
    // scheduleGestureRender can never re-enter APP.borrow_mut() (`RefCell already borrowed`).
    if (typeof setTimeout === 'function') {
      if (gpuDoneQueued) { gpuDoneQueued = s; return; }
      gpuDoneQueued = s;
      setTimeout(function () {
        var runSeq = gpuDoneQueued;
        gpuDoneQueued = 0;
        handleGpuDone(runSeq);
      }, 0);
      return;
    }
    handleGpuDone(s);
  }
  function handleGpuDone(seq) {
    if (!W || !ready || !W.viz_on_gpu_done) return;
    try {
      var now = performance.now();
      var rep = JSON.parse(W.viz_on_gpu_done(seq >>> 0, now, detectedHz || 60));
      if (rep.hud) setText('hud-perf', rep.hud);
      // Exclude one-off shadow rebuilds (12) and PT tiles (13) from steady-state orbit lag.
      if (rep.matched && rep.bucket !== 12 && rep.bucket !== 13) {
        lastBucketGpuMs = rep.gpu || 0;
      }
      if ((rep.flush || gestureDirty) && !playing) {
        // Clear any pending 120 ms WAIT_GPU watchdog so onGpuDone wakes immediately
        // instead of being dropped by `if (gestureTimer) return;` (~8.3 FPS cap).
        if (gestureTimer) { clearTimeout(gestureTimer); gestureTimer = 0; }
        scheduleGestureRender();
      } else if (rep.matched && rep.bucket === 13 && ptActiveLoop && ptStepFn && !playing && activePointers === 0 && isRenderMode()) {
        // Chain next PT tile immediately on GPU completion (yield 0ms so UI touches preempt).
        if (ptBgTimer) { clearTimeout(ptBgTimer); ptBgTimer = 0; }
        ptBgTimer = setTimeout(ptStepFn, 0);
      }
    } catch (_) {}
  }
  function scheduleGestureRender() {
    if (!W || !ready) return;
    cancelQualitySettle();
    cancelPtSettle();
    // During playback `tick()` already draws on its active frame timer.
    if (playing) return;
    gestureDirty = true;
    if (typeof setTimeout !== 'function') { flushGestureFrame(performance.now(), false); return; }
    if (gestureTimer) return;
    var now = performance.now();
    var delay = W.viz_plan_gesture
      ? W.viz_plan_gesture(now, detectedHz || 60, false, hasRawPointer)
      : 0;
    if (delay === 0) {
      flushGestureFrame(now, false);
    } else if (delay > 0) {
      gestureTimer = setTimeout(onGestureTimer, delay);
    } else if (delay === -1) {
      // Zero-rAF mode never refreshes viz_anchor_vsync, so WAIT_RAF (-1) must
      // flush immediately when the GPU is idle instead of looping forever.
      if (!isGpuBusy(now)) {
        flushGestureFrame(now, false);
      } else {
        gestureTimer = setTimeout(function () { gestureTimer = 0; if (gestureDirty && !playing && W && ready) flushGestureFrame(performance.now(), false); }, 120);
      }
    } else if (delay === -2) {
      // Safety-net watchdog: onGpuDone normally wakes sooner, but if the browser
      // delays/drops on_submitted_work_done, touch & drag must never freeze dead.
      gestureTimer = setTimeout(function () { gestureTimer = 0; if (gestureDirty && !playing && W && ready) flushGestureFrame(performance.now(), false); }, 120);
    }
  }
  function probeRefreshRate() {
    // Zero-rAF: default to 60 Hz until passive deltas in recordPerfSample() raise it.
    if (detectedHz === 0) applyDetectedHz(60);
  }
  function scheduleRefreshProbe(delayMs) {
    if (typeof setTimeout !== 'function') return;
    if (probeDelayTimer) clearTimeout(probeDelayTimer);
    probeDelayTimer = setTimeout(function () {
      probeDelayTimer = 0;
      probeRefreshRate();
    }, delayMs || 200);
  }
  // FPS meter: counts every presented frame (rAF playback ticks AND on-demand
  // renderNow from rotate/pan/zoom/scrub/inertia). A sliding 1 s window of
  // frame timestamps gives the rate; once no frame has presented for
  // FPS_IDLE_MS the renderer is efficiently paused, shown as infinity.
  var FPS_WINDOW_MS = 1000, FPS_IDLE_MS = 500;
  var fpsFrames = [];
  function recordFrame() {
    var t = performance.now();
    fpsFrames.push(t);
    while (fpsFrames.length && t - fpsFrames[0] > FPS_WINDOW_MS) fpsFrames.shift();
  }
  function updateFpsLabel() {
    var el = $('hud-fps');
    if (!el) return;
    var t = performance.now();
    while (fpsFrames.length && t - fpsFrames[0] > FPS_WINDOW_MS) fpsFrames.shift();
    var last = fpsFrames.length ? fpsFrames[fpsFrames.length - 1] : 0;
    var hz = (typeof detectedHz === 'number' && detectedHz > 0) ? detectedHz : 0;
    if (!last || t - last > FPS_IDLE_MS) {
      el.textContent = hz ? ('\u221E FPS (Idle \u00B7 ' + hz + ' Hz)') : '\u221E FPS (Idle)';
      return;
    }
    var span = Math.max(1, last - fpsFrames[0]);
    var fps = fpsFrames.length > 1 ? (fpsFrames.length - 1) * 1000 / span : 1000 / Math.max(1, t - last);
    // Avg frame interval over the same window: the number that tells whether
    // 90-120 fps playback is in reach (11.1ms @90, 8.3ms @120). Same window
    // as fps so the two always agree (fps == 1000/avgMs by construction).
    var avgMs = fpsFrames.length > 1 ? span / (fpsFrames.length - 1) : Math.max(1, t - last);
    el.textContent = Math.round(fps) + (hz ? '/' + hz : '') + ' FPS \u00B7 ' + avgMs.toFixed(1) + 'ms';
  }
  // Started from DOMContentLoaded (startFpsLabel), not at module eval, so the
  // vm-based viewer test harnesses that lack timers still load the script.
  var fpsTimer = 0;
  function startFpsLabel() {
    if (fpsTimer || typeof setInterval !== 'function') return;
    fpsTimer = setInterval(updateFpsLabel, 200);
    updatePerfLabel();
    scheduleRefreshProbe(250);
  }
  var ptSettleTimer = 0;
  var ptBgTimer = 0;
  var ptSppCap = (function () {
    try {
      var saved = parseInt(localStorage.getItem('tessera_pt_spp_cap') || '64', 10);
      if ([16, 32, 64, 128, 256].indexOf(saved) !== -1) return saved;
    } catch (_) {}
    return 64;
  })();
  var ptActiveLoop = false;
  var ptStepFn = null;
  function cancelPtSettle() {
    ptActiveLoop = false;
    ptStepFn = null;
    if (ptSettleTimer) { clearTimeout(ptSettleTimer); ptSettleTimer = 0; }
    if (ptBgTimer) { clearTimeout(ptBgTimer); ptBgTimer = 0; }
  }
  function isRenderMode() {
    var rb = $('btn-mode-render');
    return !!(rb && rb.classList.contains('active'));
  }
  function schedulePtSettle() {
    cancelPtSettle();
    if (!W || !ready || playing || perfState.tier > 0 || !W.viz_pt_step || typeof setTimeout !== 'function') return;
    if (!isRenderMode()) return;
    ptSettleTimer = setTimeout(function () {
      ptSettleTimer = 0;
      ptActiveLoop = true;
      var ptStartMs = Date.now();
      var lastPtSpp = -1;
      var scheduleNext = function (fn, presented) {
        if (typeof document !== 'undefined' && document.hidden) {
          ptBgTimer = setTimeout(fn, 4);
        } else if (presented) {
          ptBgTimer = setTimeout(fn, 0);
        } else {
          // Fallback timer if onGpuDone hasn't already woken the next tile.
          ptBgTimer = setTimeout(fn, 32);
        }
      };
      var step = function () {
        ptBgTimer = 0;
        if (!ptActiveLoop || !W || !ready || playing || activePointers > 0 || !isRenderMode()) {
          ptActiveLoop = false;
          ptStepFn = null;
          return;
        }
        try {
          var res = JSON.parse(W.viz_pt_step());
          var targetSpp = (typeof res.max_spp === 'number' && res.max_spp > 0)
            ? Math.min(ptSppCap, res.max_spp)
            : ptSppCap;
          var reachedCap = (typeof res.spp === 'number') && res.spp >= targetSpp;
          var keepGoing = !!res.active && !reachedCap;
          if (res.presented && res.hud) { syncHud(res.hud); recordFrame(); }
          if (typeof res.spp === 'number' && targetSpp > 0) {
            var ptDone = !keepGoing && res.spp >= targetSpp;
            if (res.presented || ptDone || (keepGoing && res.spp !== lastPtSpp)) {
              lastPtSpp = res.spp;
              var pct = Math.min(100, Math.round((res.spp / targetSpp) * 100));
              var elapsedS = Math.max(0, (Date.now() - ptStartMs) / 1000);
              var ptFull = ptDone
                ? ('PT Done · ' + res.spp + '/' + targetSpp + ' spp · ' + elapsedS.toFixed(1) + 's')
                : ('PT ' + res.spp + '/' + targetSpp + ' spp · ' + pct + '% · ' + elapsedS.toFixed(1) + 's');
              var ptPill = ptDone
                ? ('PT ' + res.spp + '/' + targetSpp + ' Done · ' + elapsedS.toFixed(0) + 's')
                : ('PT ' + res.spp + '/' + targetSpp + ' (' + pct + '%) ' + elapsedS.toFixed(0) + 's');
              setText('hud-active-feature', ptFull);
              if (!window.__statusOverride) {
                setText('paf-text', ptPill);
                recordAction(ptFull);
              }
            }
          }
          if (keepGoing) {
            scheduleNext(step, !!res.presented);
          } else {
            ptActiveLoop = false;
            ptStepFn = null;
          }
        } catch (err) {
          ptActiveLoop = false;
          ptStepFn = null;
          TelemetryLog('error', 'pt step failed: ' + fmtErr3d(err));
        }
      };
      ptStepFn = step;
      scheduleNext(step, true);
    }, 180);
  }
  function renderNow() {
    // Camera ops + layer scrub present synchronously: call render_now and
    // sync HUD in the same task (no one-frame lag like the old gated loop).
    // CLAIM-1003: the old silent catch turned every GPU failure (NaN camera,
    // lost device, validation) into an unexplained freeze with no log.
    // Report the first occurrence of each distinct error via telemetry.
    try {
      if (W && ready) {
        var cpuT0 = performance.now();
        syncHud(W.viz_render_now()); recordFrame();
        lastCpuMs = performance.now() - cpuT0;
        schedulePtSettle();
      }
      // BROKEN-1125: the boot veil paints at first contentful paint and
      // must die on the first PRESENTED frame — not at init resolve (the
      // surface can still be blank then) and not at model load (the plate
      // is already 3D). One-shot, idempotent, inside the success path so
      // a failed render never hides the loading state.
      if (!veilHidden) {
        veilHidden = true;
        try { var v = $('native-boot-veil'); if (v) v.style.display = 'none'; } catch (_) {}
        try { TelemetryLog('error', 'cold-start first-frame ' + Math.round(performance.now() - coldT0) + 'ms (gpu-ready ' + coldGpuMs + 'ms)'); } catch (_) {}
      }
    } catch (e) {
      var msg = String((e && e.message) || e);
      if (msg !== lastRenderErr) { lastRenderErr = msg; TelemetryLog('error', 'renderNow: ' + msg); showError('Render failed \u2014 tap for details', 'Render failed: ' + fmtErr3d(e)); }
    }
  }

  function setLayerRange(minI, maxI, frac1) {
    maxI = Math.max(0, Math.min(maxLayer, maxI | 0));
    minI = Math.max(0, Math.min(maxI, minI | 0));
    curLayerMin = minI;
    curLayer = maxI;
    syncVerticalLayerBar();
    if (!W || !ready) return;
    try {
      var f = frac1 !== undefined ? Math.max(0, Math.min(1, frac1)) : (curIntra1000 / 1000);
      if (W.viz_set_layer_range) {
        syncHud(W.viz_set_layer_range(minI, maxI, f));
      } else if (frac1 !== undefined) {
        syncHud(W.viz_set_layer_frac(maxI, f));
      } else {
        syncHud(W.viz_set_layer(maxI));
      }
      recordFrame();
      schedulePtSettle();
    } catch (e) { TelemetryLog('warn', 'setLayerRange: ' + e); }
  }

  function setLayer(i, frac1) {
    i = Math.max(0, Math.min(maxLayer, i | 0));
    setLayerRange(Math.min(curLayerMin, i), i, frac1);
  }

  function TelemetryLog(level, msg) {
    try {
      if (window.Telemetry && Telemetry.log) Telemetry.log(level, 'native: ' + msg);
      else if (level === 'error') console.error('native: ' + msg);
    } catch (_) {}
  }

  // CLAIM-1108: the phone 3D load failed with "native autoload failed:
  // undefined" — a thrown non-Error (or bare rejection) has no .message,
  // and the per-URL fetch helper swallowed which path failed. fmtErr3d never
  // prints "undefined" (stack -> message -> String + typeof); stage3d keeps
  // a ring of timestamped load stages that ride into the error overlay and
  // telemetry; ?debug3d=1 pins a live stage panel to the page for screenshots.
  function fmtErr3d(err) {
    try {
      if (err === null || err === undefined) return '(empty rejection, typeof ' + typeof err + ')';
      if (err.stack) return String(err.stack);
      if (err.message) return String(err.message);
      return String(err) + ' (typeof ' + typeof err + ')';
    } catch (f) { return '(unformattable error: ' + f + ')'; }
  }
  var DEBUG3D = (function () {
    try { return /[?&]debug3d=1(?:&|$)/.test(window.location.search); } catch (_) { return false; }
  })();
  var stages3d = [];
  window.__debug3d = { stages: stages3d, fmtErr: fmtErr3d };
  function renderDebug3d() {
    try {
      // CLAIM-1108: the host pre element ships in index.html (dom_refs pins
      // every referenced id) hidden; the flag only reveals and fills it.
      var el = document.getElementById('debug3d-panel');
      if (!el) {
        el = document.createElement('pre');
        el.id = 'debug3d-panel';
        document.body.appendChild(el);
      }
      el.style.cssText = 'position:fixed;left:8px;bottom:8px;z-index:10000;max-width:92vw;max-height:38vh;overflow:auto;background:rgba(10,14,20,0.92);color:#7df9a8;font:11px/1.5 monospace;padding:8px 10px;border:1px solid #00d26a;border-radius:8px;white-space:pre-wrap;display:block;';
      el.textContent = stages3d.join(String.fromCharCode(10));
    } catch (_) {}
  }
  // CLAIM-1141: stage timestamps render in the viewer's LOCAL timezone,
  // not UTC, so the log reads in wall-clock time. Numeric offset keeps
  // it unambiguous across zones; millis preserved for ordering.
  function fmtLocal3d(d) {
    var p = function (n, w) { n = String(n); while (n.length < (w || 2)) n = '0' + n; return n; };
    var off = -d.getTimezoneOffset(); // minutes east of UTC
    var a = Math.abs(off);
    return d.getFullYear() + '-' + p(d.getMonth() + 1) + '-' + p(d.getDate()) + ' ' +
      p(d.getHours()) + ':' + p(d.getMinutes()) + ':' + p(d.getSeconds()) + '.' + p(d.getMilliseconds(), 3) +
      ' ' + (off >= 0 ? '+' : '-') + p(Math.floor(a / 60)) + ':' + p(a % 60);
  }
  function stage3d(name, detail) {
    try {
      var line = fmtLocal3d(new Date()) + ' 3D[' + name + ']' + (detail ? ' ' + detail : '');
      stages3d.push(line);
      if (stages3d.length > 120) stages3d.shift();
      if (window.Telemetry && Telemetry.log) Telemetry.log('info', 'native: ' + line);
      else if (window.console && console.log) console.log('native: ' + line);
      if (DEBUG3D) renderDebug3d();
    } catch (_) {}
  }

  function fetchFileWithFallbacks(paths, opt) {
    // BROKEN-1125: opt.cache lets the browser cache the STATIC boot
    // fixture (benchy.vir, 8MB) instead of re-downloading it over phone
    // WiFi on every reload. Explicit ?vir= URLs stay no-store: they can
    // point at just-sliced output.
    var allowCache = !!(opt && opt.cache);
    return new Promise(function (resolve, reject) {
      var i = 0;
      (function next() {
        if (i >= paths.length) return reject(new Error('All fallback paths failed: ' + paths.join(', ')));
        var p = paths[i++];
        var label = String(p).split('/').pop() || 'model';
        stage3d('fetch-try', p);
        var tF0 = 0;
        try { tF0 = performance.now(); } catch (_) {}
        fetch(p, allowCache ? {} : { cache: 'no-store' }).then(function (r) {
          if (!r.ok) {
            stage3d('fetch-status', p + ' -> HTTP ' + r.status);
            throw new Error('HTTP ' + r.status);
          }
          // BROKEN-1125: stream progress into the badge so a slow link
          // reads as progress, never a stall. No reader or no length
          // header -> single arrayBuffer() exactly as before.
          var total = 0, gzipped = false;
          try { total = parseInt(r.headers.get('content-length') || '0', 10) || 0; } catch (_) {}
          try { gzipped = /gzip/i.test(r.headers.get('content-encoding') || ''); } catch (_) {}
          if (!r.body || !r.body.getReader || !total) return r.arrayBuffer();
          var reader = r.body.getReader(), chunks = [], got = 0;
          var pump = function () {
            return reader.read().then(function (part) {
              if (part.done) {
                var buf = new Uint8Array(got), off = 0, k;
                for (k = 0; k < chunks.length; k++) { buf.set(chunks[k], off); off += chunks[k].length; }
                return buf.buffer;
              }
              chunks.push(part.value); got += part.value.length;
              // Under gzip the reader yields DECODED bytes while
              // content-length counts wire bytes, so % would overshoot —
              // show MB instead.
              try {
                showLoading(gzipped
                  ? ('Streaming ' + label + ' ' + (got / 1048576).toFixed(1) + 'MB')
                  : ('Streaming ' + label + ' ' + Math.min(99, Math.round(got / total * 100)) + '%'));
              } catch (_) {}
              return pump();
            });
          };
          return pump();
        }).then(function (buf) {
          stage3d('fetch-ok', p + ' ' + ((buf && buf.byteLength) || 0) + 'B');
          try { coldFetchMs = Math.round(performance.now() - tF0); } catch (_) {}
          resolve({ path: p, buffer: buf });
        }, function (e) { stage3d('fetch-fail', p + ' ' + fmtErr3d(e)); next(); })
        .catch(function (e) { stage3d('fetch-fail', p + ' ' + fmtErr3d(e)); next(); });
      })();
    });
  }

  // CLAIM-1128: chunked `.vir` parse — download already streamed above;
  // the parse itself is now sliced into <=64-layer polls with a
  // setTimeout(0) yield between them, so plate/JS/DOM/3D stay alive while
  // layers slot in. `begin` clears the slot to the empty plate first.
  function loadBytesAsModelChunked(fileName, arrayBuffer, done) {
    var bytes = new Uint8Array(arrayBuffer);
    var beginRes, total = 0;
    try {
      beginRes = W.viz_load_slot_begin(0, fileName || 'stream.vir', bytes);
    } catch (e) {
      return done(e);
    }
    try { total = (JSON.parse(beginRes).total || 0); } catch (_) {}
    if (!total) return done(new Error('chunked begin returned no layers: ' + beginRes));
    lastFileName = fileName || lastFileName;
    setText('hud-file-name', lastFileName);
    var pill = $('hud-file-name-pill');
    if (pill) pill.textContent = lastFileName;
    var tP0 = 0;
    try { tP0 = performance.now(); } catch (_) {}
    var lid = 0;
    try { lid = (JSON.parse(beginRes).lid || 0); } catch (_) {}
    (function poll() {
      var r;
      try {
        r = JSON.parse(W.viz_load_slot_poll(0, 10, lid));
      } catch (e) { return done(e); }
      // A newer load superseded this loop (stale id): stop silently — the
      // winning loop owns the badge and the completion ping from here on.
      if (r && r.stale) return;
      if (!r.done) {
        try { showLoading('Loading layers ' + (r.loaded || 0) + '/' + (r.total || total)); } catch (_) {}
        setTimeout(poll, 0);
        return;
      }
      var chunkedMs = 0;
      try { chunkedMs = Math.round(performance.now() - tP0); } catch (_) {}
      r._chunkedMs = chunkedMs;
      done(null, r);
    })();
  }
  // CLAIM-1136: stream-as-you-load. Network bytes pump straight into
  // `viz_load_stream_begin/push/finish`: the slot paints the empty plate at
  // once, then layers stack bottom-up as their blocks land (badge + sliders
  // follow via each push's HUD — no camera_fit until the seal, so the view
  // never jumps mid-stream). Non-VIRC bytes (e.g. ?vir= gcode) or a missing
  // reader fall back to the buffered chunked path with NO re-fetch: the
  // first chunk is magic-sniffed and re-used. Old cached wasm without the
  // stream exports never enters (caller checks), so it keeps working.
  function fetchAndStreamVir(paths, name, allowCache) {
    return new Promise(function (resolve, reject) {
      var i = 0;
      (function tryNext() {
        if (i >= paths.length) return reject(new Error('All fallback paths failed: ' + paths.join(', ')));
        var p = paths[i++];
        var label = String(p).split('/').pop() || 'model';
        stage3d('fetch-try', p);
        var tF0 = 0;
        try { tF0 = performance.now(); } catch (_) {}
        var failed = function (e) { stage3d('fetch-fail', p + ' ' + fmtErr3d(e)); tryNext(); };
        fetch(p, allowCache ? {} : { cache: 'no-store' }).then(function (r) {
          if (!r.ok) {
            stage3d('fetch-status', p + ' -> HTTP ' + r.status);
            throw new Error('HTTP ' + r.status);
          }
          var total = 0;
          try { total = parseInt(r.headers.get('content-length') || '0', 10) || 0; } catch (_) {}
          if (!r.body || !r.body.getReader) return r.arrayBuffer().then(function (buf) { return { buffered: buf }; });
          var reader = r.body.getReader(), lid = 0, got = 0, streamedBytes = 0, first = true, useBuffer = false, chunks = [];
          // Batched pushes: network chunks arrive far faster than a frame
          // (hundreds of reads for an 8MB model, one render + full GPU
          // re-upload each). Accumulate and flush at most once per
          // animation frame, so a load costs dozens of renders not
          // hundreds; the final flush before finish() keeps every byte.
          var pend = [], streamDead = false, flushScheduled = false;
          var pushBatch = function (batch) {
            var n = 0, k;
            for (k = 0; k < batch.length; k++) n += batch[k].length;
            var flat = new Uint8Array(n), off = 0;
            for (k = 0; k < batch.length; k++) { flat.set(batch[k], off); off += batch[k].length; }
            var pr;
            try { pr = JSON.parse(W.viz_load_stream_push(flat, lid)); }
            catch (e) { streamDead = true; try { reader.cancel(); } catch (_) {} try { W.viz_load_slot_abort(); } catch (_) {} throw e; }
            if (pr && pr.stale) { streamDead = true; try { reader.cancel(); } catch (_) {} return null; }
            try {
              if (pr.total) showLoading('Streaming layers ' + (pr.loaded || 0) + '/' + pr.total);
              else showLoading('Streaming layers ' + (pr.loaded || 0));
            } catch (_) {}
            // Progressive follow: sliders track the newest painted layer
            // via the push HUD (same parser the seal path uses); no
            // camera_fit here, so the framing never jumps mid-stream.
            try { if (pr.hud) syncHud(pr.hud); } catch (_) {}
            return pr;
          };
          var scheduleFlush = function () {
            if (flushScheduled || streamDead || useBuffer) return;
            flushScheduled = true;
            var run = function () {
              flushScheduled = false;
              if (streamDead || useBuffer || !pend.length) return;
              var batch = pend; pend = [];
              try { pushBatch(batch); }
              catch (e) { try { showLoading('Stream error: ' + fmtErr3d(e)); } catch (_) {} }
            };
            setTimeout(run, 0);
          };
          var beginRes;
          try {
            beginRes = W.viz_load_stream_begin(0, name || 'stream.vir');
            try { lid = (JSON.parse(beginRes).lid || 0); } catch (_) {}
          } catch (e) { throw e; }
          lastFileName = name || lastFileName;
          setText('hud-file-name', lastFileName);
          var pill0 = $('hud-file-name-pill');
          if (pill0) pill0.textContent = lastFileName;
          stage3d('stream-begin', label + ' lid=' + lid);
          var pump = function () {
            return reader.read().then(function (part) {
              if (streamDead) return { superseded: true };
              if (part.done) {
                try { coldFetchMs = Math.round(performance.now() - tF0); } catch (_) {}
                if (useBuffer) {
                  var buf = new Uint8Array(got), off = 0, k;
                  for (k = 0; k < chunks.length; k++) { buf.set(chunks[k], off); off += chunks[k].length; }
                  try { W.viz_load_slot_abort(); } catch (_) {}
                  stage3d('stream-fallback', label + ' buffered ' + got + 'B');
                  return { buffered: buf.buffer };
                }
                if (pend.length) {
                  var tail = pend; pend = [];
                  var tpr;
                  try { tpr = pushBatch(tail); }
                  catch (e) { throw e; }
                  if (!tpr) return { superseded: true };
                }
                var fres;
                try { fres = JSON.parse(W.viz_load_stream_finish(lid)); }
                catch (e) { throw e; }
                if (fres && fres.stale) { try { reader.cancel(); } catch (_) {} return { superseded: true }; }
                try { TelemetryLog('error', 'cold-start stream-seal ' + Math.round(performance.now() - tF0) + 'ms (' + fres.layers + ' layers)'); } catch (_) {}
                stage3d('stream-done', label + ' ' + fres.layers + ' layers');
                return { streamed: fres };
              }
              var v = part.value;
              streamedBytes += v ? v.length : 0;
              if (first) {
                first = false;
                if (!(v && v.length >= 4 && v[0] === 0x56 && v[1] === 0x49 && v[2] === 0x52 && v[3] === 0x43)) useBuffer = true;
              }
              if (useBuffer) { chunks.push(v); got += v.length; return pump(); }
              pend.push(v);
              scheduleFlush();
              return pump();
            });
          };
          return pump().then(function (out) {
            stage3d('fetch-ok', p + ' ' + streamedBytes + 'B');
            return out;
          });
        }).then(function (out) {
          if (!out) return tryNext();
          if (out.buffered) return resolve({ buffered: out.buffered, path: p });
          if (out.streamed) {
            try {
              var hudText = syncHudFromLoad(out.streamed.hud);
              TelemetryLog('info', 'native: loaded ' + name + ' (streamed)');
              return resolve({ hud: hudText });
            } catch (ex) { return reject(ex); }
          }
          return resolve(out); // { superseded: true }: newer load owns the UI
        }, failed).catch(failed);
      })();
    });
  }

  var pendingPreserveView = null;
  var userMovedCamera = false;
  var autoloadedDefaultBenchy = false;

  function syncHudFromLoad(hudText) {
    if (!lastMeshStats && /benchy/i.test(String(lastFileName || ''))) {
      setMeshStats(BUNDLED_BENCHY_MESH);
    }
    booted = true;
    clearError();
    var keep = pendingPreserveView;
    pendingPreserveView = null;
    var preserveView = !!(keep && keep.preserveView);
    var n = 0;
    try { n = W.viz_layer_count(); } catch (lcErr) { throw new Error('Layer count failed: ' + fmtErr3d(lcErr)); }
    var vs = $('v-layer-slider'), vmin = $('v-layer-min-slider'), intra = $('intralayer-slider');
    if (preserveView) {
      maxLayer = Math.max(0, n - 1);
      curLayer = typeof keep.layer === 'number' ? Math.min(maxLayer, Math.max(0, keep.layer)) : maxLayer;
      curLayerMin = typeof keep.layerMin === 'number' ? Math.min(curLayer, Math.max(0, keep.layerMin)) : 0;
      curIntra1000 = typeof keep.intra1000 === 'number' ? Math.min(1000, Math.max(0, keep.intra1000)) : 1000;
      setSliderMax(maxLayer);
      if (vs) vs.value = String(curLayer);
      if (vmin) vmin.value = String(curLayerMin);
      if (intra) intra.value = String(curIntra1000);
      setText('play-progress-display', Math.round(curIntra1000 / 10) + '%');
      setLayerRange(curLayerMin, curLayer, curIntra1000 / 1000);
    } else {
      maxLayer = Math.max(0, n - 1); curLayerMin = 0; curLayer = maxLayer; curIntra1000 = 1000;
      setSliderMax(maxLayer);
      if (vs) vs.value = String(maxLayer);
      if (vmin) vmin.value = '0';
      if (intra) intra.value = '1000';
      setText('play-progress-display', '100%');
      setLayer(maxLayer, 1.0);
      if (!userMovedCamera) {
        try { if (W.viz_camera_fit) { syncHud(W.viz_camera_fit()); recordFrame(); } } catch (e) {}
      }
    }
    window.__viewerReady = { file: lastFileName, layers: n, native: NATIVE_BUILD };
    showLoading('Native ready \u2014 ' + lastFileName + ' (' + n + ' layers)');
    dbg3dPing('model:' + lastFileName + ':' + n);
    try { TelemetryLog('error', 'cold-start model-ready ' + Math.round(performance.now() - coldT0) + 'ms (fetch ' + coldFetchMs + 'ms, ' + n + ' layers)'); } catch (_) {}
    return hudText;
  }


  // --- Off-thread `.vir` PT SAH BVH Web Worker (zero-copy Transferable) ---
  var virWorker = null;
  var virBvhJobId = 0;

  function ensureVirWorker() {
    if (virWorker) return virWorker;
    if (typeof Worker !== 'function') return null;
    try {
      var w = new Worker('./vir_worker.js', { type: 'module' });
      w.onmessage = function (ev) {
        var msg = ev && ev.data;
        if (!msg) return;
        if (msg.type === 'bvh_ready') {
          if (msg.jobId !== virBvhJobId) return;
          if (!W || !ready || typeof W.viz_upload_prebuilt_pt_bvh !== 'function') return;
          var tUp0 = performance.now();
          try {
            var nodesU8 = new Uint8Array(msg.nodesBuffer);
            var beadsU8 = new Uint8Array(msg.beadsBuffer);
            var uploaded = W.viz_upload_prebuilt_pt_bvh(nodesU8, beadsU8, msg.beadCount >>> 0, 0x1ffe);
            var uploadMs = performance.now() - tUp0;
            window.__virWorkerStats = {
              jobId: msg.jobId,
              beadCount: msg.beadCount >>> 0,
              layerCount: msg.layerCount >>> 0,
              nodesBytes: nodesU8.byteLength,
              beadsBytes: beadsU8.byteLength,
              parseMs: Math.round(msg.parseMs * 10) / 10,
              bvhMs: Math.round(msg.bvhMs * 10) / 10,
              workerTotalMs: Math.round(msg.totalMs * 10) / 10,
              mainUploadMs: Math.round(uploadMs * 10) / 10,
              uploadedBeads: uploaded >>> 0,
            };
            TelemetryLog(
              'info',
              'vir-worker BVH ready: ' + (msg.beadCount >>> 0) + ' beads (worker parse ' +
              Math.round(msg.parseMs) + 'ms + BVH ' + Math.round(msg.bvhMs) + 'ms, main upload ' +
              uploadMs.toFixed(1) + 'ms)',
            );
          } catch (upErr) {
            TelemetryLog('warn', 'vir-worker upload skipped: ' + (upErr && upErr.message || upErr));
          }
        } else if (msg.type === 'bvh_error') {
          TelemetryLog('warn', 'vir-worker error: ' + msg.error);
        }
      };
      w.onerror = function (err) {
        TelemetryLog('warn', 'vir-worker failed: ' + (err && err.message || err));
      };
      virWorker = w;
      return w;
    } catch (_) {
      return null;
    }
  }

  function prebuildVirBvhInWorker(arrayBuffer) {
    if (!arrayBuffer || arrayBuffer.byteLength < 4) return;
    if (!W || typeof W.viz_upload_prebuilt_pt_bvh !== 'function') return;
    var hdr = new Uint8Array(arrayBuffer, 0, 4);
    if (hdr[0] !== 0x56 || hdr[1] !== 0x49 || hdr[2] !== 0x52 || hdr[3] !== 0x43) return;
    var w = ensureVirWorker();
    if (!w) return;
    var jobId = ++virBvhJobId;
    var copy = arrayBuffer.slice(0);
    try {
      w.postMessage(
        { type: 'build_bvh', jobId: jobId, virBuffer: copy, printedMask: 0x1ffe, pkgUrl: './pkg/vectra_layer_viz.js' },
        [copy],
      );
    } catch (_) {}
  }

  function loadBytesAsModel(fileName, arrayBuffer) {
    if (!W || !ready) return 'wasm not ready';
    var isVir = /\.vir$/i.test(fileName || '') || (arrayBuffer && arrayBuffer.byteLength >= 4 && String.fromCharCode.apply(null, new Uint8Array(arrayBuffer, 0, 4)) === 'VIRC');
    // For in-place preserveView updates (e.g. switching gyroid saddle mode),
    // use atomic single-shot viz_load_slot so the new geometry replaces the old
    // in one frame with no empty-plate flash or 0 -> top streaming animation.
    var atomicSwap = !!(pendingPreserveView && pendingPreserveView.preserveView);
    if (!atomicSwap && isVir && W.viz_load_slot_begin && W.viz_load_slot_poll) {
      // Async chunked path: return a promise; callers that need sync
      // (file picker) chain on it. autoload below handles the promise.
      return new Promise(function (resolve, reject) {
        loadBytesAsModelChunked(fileName, arrayBuffer, function (e, r) {
          if (e) return reject(e);
          try {
            var hudOut = syncHudFromLoad(r.hud);
            prebuildVirBvhInWorker(arrayBuffer);
            resolve(hudOut);
          } catch (ex) { reject(ex); }
        });
      });
    }
    var bytes = new Uint8Array(arrayBuffer);
    var res = W.viz_load_slot(0, fileName || 'stream.vir', bytes);
    lastFileName = fileName || lastFileName;
    setText('hud-file-name', lastFileName);
    var pill2 = $('hud-file-name-pill');
    if (pill2) pill2.textContent = lastFileName;
    var hudOut = syncHudFromLoad(res);
    if (isVir) prebuildVirBvhInWorker(arrayBuffer);
    return hudOut;
  }
  window.loadAndDisplayFile = loadBytesAsModel;

  // --- Pure Rust/WASM WebGPU boot (no Three.js fallback) ---
  function hideBootVeil() {
    try { var bv = $('native-boot-veil'); if (bv) bv.style.display = 'none'; veilHidden = true; } catch (_) {}
  }
  window.__onNativeGpuError = function (msg) {
    hideBootVeil();
    var text = String(msg || 'Unknown WebGPU device error');
    showError('Renderer failed \u2014 tap for details', text);
    TelemetryLog('error', text);
  };

  // Early parallel prefetch: resolve backend mode (local server vs static WASM)
  // and read cached default benchy.vir from IndexedDB while WASM + WebGPU boot.
  var _earlyFpPromise = null;
  var _earlyIdbPromise = null;
  function resolveBackendFingerprint() {
    if (_earlyFpPromise) return _earlyFpPromise;
    if (lastCliFp) {
      _earlyFpPromise = Promise.resolve(lastCliFp);
      return _earlyFpPromise;
    }
    if (isStaticPagesHost()) {
      sliceBackendMode = 'wasm';
      window.__staticClientMode = true;
      _earlyFpPromise = fetch('./version.json', { cache: 'no-store' }).then(function (vr) {
        return (vr && vr.ok) ? vr.json() : null;
      }).catch(function () { return null; }).then(function (v) {
        staticBuildTag = (v && (v.build_tag || v.commit)) || staticBuildTag || 'v1';
        lastCliFp = 'wasm-' + staticBuildTag;
        return lastCliFp;
      });
      return _earlyFpPromise;
    }
    _earlyFpPromise = fetch('/api/slice/status').then(function (r) {
      if (r && r.ok) return r.json();
      return null;
    }).then(function (st) {
      if (st && (st.cli_fingerprint || st.ready || st.layer_height_mm)) {
        sliceBackendMode = 'server';
        if (st.cli_fingerprint) lastCliFp = st.cli_fingerprint;
        if (st.default_stl_info && st.default_stl_info.mesh) setMeshStats(st.default_stl_info.mesh);
        TelemetryLog('info', '[Backend] Connected to local server (/api/slice/*)');
        return lastCliFp;
      }
      // Static / self-hosted mode: resolve build tag from ./version.json so IndexedDB
      // .vir cache works on every reload and auto-invalidates on new dist/ builds.
      sliceBackendMode = 'wasm';
      window.__staticClientMode = true;
      return fetch('./version.json', { cache: 'no-store' }).then(function (vr) {
        return (vr && vr.ok) ? vr.json() : null;
      }).catch(function () { return null; }).then(function (v) {
        staticBuildTag = (v && (v.build_tag || v.commit)) || staticBuildTag || 'v1';
        lastCliFp = 'wasm-' + staticBuildTag;
        TelemetryLog('info', '[Backend] Static client-side WASM mode (' + lastCliFp + ')');
        return lastCliFp;
      });
    }).catch(function () {
      sliceBackendMode = 'wasm';
      window.__staticClientMode = true;
      lastCliFp = 'wasm-' + (staticBuildTag || 'v1');
      TelemetryLog('info', '[Backend] Static client-side WASM mode (' + lastCliFp + ')');
      return lastCliFp;
    });
    return _earlyFpPromise;
  }

  // --- WASM boot: dynamic import of the regenerated pkg, then GPU init ---
  function boot() {
    showLoading('Loading native renderer...');
    // Overlap fingerprint + IndexedDB lookup with WASM compile & WebGPU init.
    var virParamEarly = null;
    try { virParamEarly = new URLSearchParams(window.location.search).get('vir'); } catch (_) {}
    if (!virParamEarly) {
      // Kick off backend fingerprint probe in background while immediately reading
      // the stable cached Benchy from IndexedDB with ZERO network round-trip wait.
      resolveBackendFingerprint().catch(function () {});
      _earlyIdbPromise = idbLruGet(DEFAULT_BENCHY_STABLE_KEY).then(function (hit) {
        if (hit && hit.ab) return hit;
        return resolveBackendFingerprint().then(function (fp) {
          return fp ? idbLruGet(fp + '|default:benchy|standard') : null;
        });
      }).catch(function () { return null; });
    }
    var bootFailed = function (e) {
      hideBootVeil();
      var detail = e && (e.message || e) || e;
      showError('Renderer failed \u2014 tap for details',
        'Native WebGPU renderer failed to initialize: ' + detail);
      TelemetryLog('error', 'wasm boot failed: ' + (e && (e.stack || e.message) || e));
    };
    import('./pkg/vectra_layer_viz.js').then(function (mod) {
      var init = mod.default;
      return init().then(function () { return mod; });
    }).then(function (mod) {
      W = mod;
      var sz = sizeCanvas();
      return W.viz_init_gpu('webgl-canvas', sz.w, sz.h);
    }).then(function (info) {
      ready = true;
      try { coldGpuMs = Math.round(performance.now() - coldT0); } catch (_) {}
      TelemetryLog('info', '[Startup] WebGPU + WASM ready in ' + coldGpuMs + 'ms (' + info + ')');
      window.__nativeWasm = W;
      try { if (W.viz_set_gpu_done_cb) W.viz_set_gpu_done_cb(onGpuDone); } catch (_) {}
      updatePerfLabel();
      // Phone-probe clear override: ?clear=magenta|red|lime|blue|white|r,g,b
      // replaces the frame clear color (both pipelines) so a present fault
      // (screen stays black) reads differently from a content fault (the
      // override color shows, geometry missing). Defaults untouched otherwise.
      try {
        var cm = /[?&]clear=([^&]*)/.exec(window.location.search);
        if (cm && W.viz_debug_clear) {
          var named = { magenta: [1, 0, 1], red: [1, 0, 0], lime: [0, 1, 0], green: [0, 1, 0], blue: [0, 0, 1], white: [1, 1, 1], black: [0, 0, 0] };
          var cv = named[decodeURIComponent(cm[1]).toLowerCase()];
          if (!cv) cv = decodeURIComponent(cm[1]).split(',').map(Number);
          if (cv && cv.length === 3) W.viz_debug_clear(cv[0], cv[1], cv[2]);
        }
      } catch (_) {}
      dbg3dPing('boot:' + info);
      fitAndPresent();
      autoload();
    }).catch(bootFailed);
  }

  function fitAndPresent() {
    try { if (W.viz_camera_fit) W.viz_camera_fit(); } catch (_) {}
    renderNow();
  }

  // Persistent IndexedDB LRU cache of sliced .vir ArrayBuffers (max 8 entries)
  // keyed by (cli_fingerprint | model_key | gyroid_mode). Survives reloads and
  // tab closes so repeat loads on slow cellular/Tailscale links transfer 0 bytes.
  var IDB_NAME = 'vectra-vir-cache-v1';
  var IDB_STORE = 'virs';
  var IDB_STL_STORE = 'stls';
  var DEFAULT_BENCHY_STABLE_KEY = 'stable|default:benchy|standard';
  var SW_MODEL_CACHE_NAME = 'tessera-models-v1';
  var IDB_MAX_ENTRIES = 8;
  var IDB_STL_MAX_ENTRIES = 12;
  var _idbPromise = null;
  function openVirIdb() {
    if (_idbPromise) return _idbPromise;
    if (typeof indexedDB === 'undefined') return Promise.resolve(null);
    _idbPromise = new Promise(function (resolve) {
      try {
        var req = indexedDB.open(IDB_NAME, 2);
        req.onupgradeneeded = function () {
          var db = req.result;
          if (!db.objectStoreNames.contains(IDB_STORE)) {
            db.createObjectStore(IDB_STORE, { keyPath: 'key' });
          }
          if (!db.objectStoreNames.contains(IDB_STL_STORE)) {
            db.createObjectStore(IDB_STL_STORE, { keyPath: 'key' });
          }
        };
        req.onsuccess = function () { resolve(req.result); };
        req.onerror = function () { resolve(null); };
      } catch (_) { resolve(null); }
    });
    return _idbPromise;
  }
  function idbStoreGet(storeName, key, nameField, defaultName) {
    if (!key) return Promise.resolve(null);
    return openVirIdb().then(function (db) {
      if (!db || (db.objectStoreNames && !db.objectStoreNames.contains(storeName))) return null;
      return new Promise(function (resolve) {
        try {
          var tx = db.transaction(storeName, 'readonly');
          var st = tx.objectStore(storeName);
          var g = st.get(key);
          g.onsuccess = function () {
            var rec = g.result;
            if (rec && rec.ab) {
              var out = { ab: rec.ab };
              out[nameField] = rec[nameField] || defaultName;
              resolve(out);
            } else {
              resolve(null);
            }
          };
          g.onerror = function () { resolve(null); };
        } catch (_) { resolve(null); }
      });
    });
  }
  function idbStorePut(storeName, maxEntries, key, nameField, nameVal, defaultName, ab) {
    if (!key || !ab) return;
    openVirIdb().then(function (db) {
      if (!db || (db.objectStoreNames && !db.objectStoreNames.contains(storeName))) return;
      try {
        var tx = db.transaction(storeName, 'readwrite');
        var st = tx.objectStore(storeName);
        var rec = { key: key, ab: ab, ts: Date.now() };
        rec[nameField] = nameVal || defaultName;
        st.put(rec);
        var allReq = st.getAll();
        allReq.onsuccess = function () {
          var rows = allReq.result || [];
          if (rows.length > maxEntries) {
            rows.sort(function (a, b) { return (a.ts || 0) - (b.ts || 0); });
            for (var i = 0; i < rows.length - maxEntries; i++) {
              try { st.delete(rows[i].key); } catch (_) {}
            }
          }
        };
      } catch (_) {}
    });
  }
  // Keep IndexedDB strictly for source STL files (idbStlGet/idbStlPut); do not cache large .vir outputs.
  function idbLruGet() { return Promise.resolve(null); }
  function idbLruPut() {}
  // Persistent IndexedDB LRU cache of raw STL ArrayBuffers so repeated slicing
  // iterations (e.g. toggling gyroid mode or reloading GitHub Pages) never re-fetch
  // or re-upload the STL geometry.
  function idbStlGet(key) { return idbStoreGet(IDB_STL_STORE, key, 'name', 'model.stl'); }
  function idbStlPut(key, name, ab) { idbStorePut(IDB_STL_STORE, IDB_STL_MAX_ENTRIES, key, 'name', name, 'model.stl', ab); }

  // Client-side WASM slicer worker state (used automatically when no local
  // tools/serve.py backend is present, e.g. self-hosted GitHub Pages).
  var sliceBackendMode = null; // 'server' | 'wasm' | null (probing)
  var staticBuildTag = null;
  var activeSlicerWorker = null;
  var wasmSliceJobSeq = 0;

  function cancelWasmSlicerWorker() {
    if (activeSlicerWorker) {
      try { activeSlicerWorker.terminate(); } catch (_) {}
      activeSlicerWorker = null;
    }
  }

  function fmtMb(bytes) {
    var n = Number(bytes) || 0;
    return n >= 1048576 ? ((n / 1048576).toFixed(2) + ' MB') : ((n / 1024).toFixed(0) + ' KB');
  }

  // Forward Service Worker cache/lifecycle events directly to the UI log console.
  try {
    if (navigator.serviceWorker && navigator.serviceWorker.addEventListener) {
      navigator.serviceWorker.addEventListener('message', function (ev) {
        if (ev && ev.data && ev.data.type === 'sw_log' && ev.data.msg) {
          TelemetryLog('info', String(ev.data.msg));
        }
      });
    }
  } catch (_) {}

  function fetchBundledStl(cacheKey, name, urls) {
    return idbStlGet(cacheKey).then(function (hit) {
      if (hit && hit.ab) {
        TelemetryLog('info', '[STL Cache] HIT (IndexedDB): ' + (hit.name || name) + ' (' + fmtMb(hit.ab.byteLength) + ')');
        return hit;
      }
      TelemetryLog('info', '[STL Cache] MISS: fetching ' + name + '...');
      return fetchFileWithFallbacks(urls, { cache: true }).then(function (r) {
        var ab = r.buffer;
        idbStlPut(cacheKey, name, ab);
        TelemetryLog('info', '[STL Cache] Cached in IndexedDB: ' + name + ' (' + fmtMb(ab.byteLength) + ') from ' + r.path);
        return { name: name, ab: ab };
      });
    });
  }

  function runWasmSliceWorker(stlAb, gyroidMode, label, mySeq) {
    return new Promise(function (resolve, reject) {
      if (typeof Worker === 'undefined') {
        reject(new Error('Web Workers unavailable for client-side WASM slicing'));
        return;
      }
      cancelWasmSlicerWorker();
      var worker;
      try {
        worker = new Worker('./slicer_worker.js', { type: 'module' });
      } catch (err) {
        reject(err);
        return;
      }
      activeSlicerWorker = worker;
      var jobId = ++wasmSliceJobSeq;
      TelemetryLog('info', '[WASM Slicer] Starting client-side slice: ' + label + ' (' + (gyroidMode || 'standard') + ', ' + fmtMb(stlAb.byteLength) + ')');
      worker.onmessage = function (ev) {
        var msg = ev && ev.data;
        if (!msg || msg.jobId !== jobId) return;
        if (mySeq !== activeSliceSeq) {
          cancelWasmSlicerWorker();
          resolve({ __superseded: true });
          return;
        }
        if (msg.type === 'slice_progress') {
          showLoading('Slicing ' + label + '\n' + (msg.message || (msg.pct + '%')));
        } else if (msg.type === 'slice_complete') {
          cancelWasmSlicerWorker();
          TelemetryLog('info', '[WASM Slicer] Done: ' + (msg.totalLayers || 0) + ' layers, ' + (msg.totalPackets || 0) + ' packets, ' + ((msg.totalMs || 0) / 1000).toFixed(2) + 's (' + fmtMb(msg.virBuffer && msg.virBuffer.byteLength) + ' .vir)');
          resolve(msg);
        } else if (msg.type === 'slice_error') {
          cancelWasmSlicerWorker();
          reject(new Error(msg.error || 'WASM slice failed'));
        }
      };
      worker.onerror = function (err) {
        cancelWasmSlicerWorker();
        reject(new Error((err && err.message) || 'slicer_worker.js error'));
      };
      // Copy buffer before transfer so IndexedDB/caller retains its own ArrayBuffer.
      var copy = stlAb.slice(0);
      var pkgUrl = new URL('./pkg/vectra_layer_viz.js', window.location.href).href;
      worker.postMessage(
        { type: 'slice_stl', jobId: jobId, stlBuffer: copy, gyroidMode: gyroidMode || 'standard', pkgUrl: pkgUrl },
        [copy]
      );
    });
  }

  function autoload() {
    var virParam = null;
    try { virParam = new URLSearchParams(window.location.search).get('vir'); } catch (_) {}
    var paths = virParam ? [virParam] : ['/target/benchy.vir', 'benchy.vir', '/benchy.vir', '/viewer/benchy.vir', 'viewer/benchy.vir'];
    var name = virParam ? String(virParam).split('/').pop() : 'benchy.vir';
    var cacheT0 = performance.now();
    showLoading('Checking local cache for ' + name + '...');
    stage3d('autoload-start', name + ' via [' + paths.join(', ') + ']');
    var finishNonBlockingLoad = function (ab, sourceLabel) {
      var cacheMs = Math.round(performance.now() - cacheT0);
      showLoading('Loading ' + name + ' (' + sourceLabel + ', ' + cacheMs + 'ms)...');
      stage3d('slot-begin', name);
      var onLoaded = function (hudStr, chunkedMs) {
        lastFileName = name || lastFileName;
        setText('hud-file-name', lastFileName);
        var pill = $('hud-file-name-pill');
        if (pill) pill.textContent = lastFileName;
        syncHudFromLoad(hudStr);
        // Defer BVH worker copy by 1 macrotask so the first Benchy frame presents immediately.
        setTimeout(function () { prebuildVirBvhInWorker(ab); }, 0);
        if (!virParam) {
          autoloadedDefaultBenchy = true;
          // Always persist under the stable default Benchy key so reloads across shader/UI
          // rebuilds stream 0 bytes from local IndexedDB instead of re-downloading 11 MB.
          if (sourceLabel !== 'idb' && sourceLabel !== 'sw-cache') {
            var _cacheAb = ab;
            var _src = sourceLabel;
            setTimeout(function () {
              if (_src !== 'idb') idbLruPut(DEFAULT_BENCHY_STABLE_KEY, name, _cacheAb);
              if (_src !== 'sw-cache' && _src !== 'idb') {
                try {
                  if (typeof caches !== 'undefined' && caches.open && window.location && window.location.origin) {
                    var cKey = window.location.origin + '/__tessera_model_cache__/benchy.vir';
                    caches.open(SW_MODEL_CACHE_NAME).then(function (c) {
                      c.put(cKey, new Response(_cacheAb.slice(0), {
                        headers: { 'Content-Type': 'application/octet-stream', 'Content-Length': String(_cacheAb.byteLength) }
                      })).catch(function () {});
                    }).catch(function () {});
                  }
                } catch (_) {}
              }
            }, 1500);
          }
          if (lastCliFp) {
            var stdKey = lastCliFp + '|default:benchy|standard';
            try { if (W && W.viz_cache_tag_slot) W.viz_cache_tag_slot(0, stdKey); } catch (_) {}
            clientLruPut(stdKey, { outName: name, ab: ab });
            if (sourceLabel !== 'idb') { var _sk = stdKey, _sab = ab; setTimeout(function () { idbLruPut(_sk, name, _sab); }, 1800); }
          }
        }
        var loadTotalS = (coldT0 ? ((performance.now() - coldT0) / 1000).toFixed(2) : '?');
        var parseInfo = (typeof chunkedMs === 'number' && chunkedMs > 0) ? (', chunked parse+sweep ' + chunkedMs + 'ms') : '';
        stage3d('slot-ok', name + ' -> ' + sourceLabel + ' maxLayer=' + maxLayer);
        TelemetryLog('info', '[Startup] Loaded ' + name + ' (' + sourceLabel + ', ' + fmtMb(ab.byteLength) + ', ' + (maxLayer + 1) + ' layers' + parseInfo + ') in ' + loadTotalS + 's');
      };
      var isVir = /\.vir$/i.test(name || '') || (ab && ab.byteLength >= 4 && String.fromCharCode.apply(null, new Uint8Array(ab, 0, 4)) === 'VIRC');
      if (isVir && W && W.viz_load_slot_begin && W.viz_load_slot_poll) {
        return new Promise(function (resolve, reject) {
          loadBytesAsModelChunked(name, ab, function (err, r) {
            if (err) return reject(err);
            onLoaded(r && r.hud, r && r._chunkedMs);
            resolve();
          });
        });
      }
      var bytes = new Uint8Array(ab);
      var res = W.viz_load_slot(0, name || 'stream.vir', bytes);
      onLoaded(res, 0);
      return Promise.resolve();
    };
    var idbReady = virParam
      ? Promise.resolve(null)
      : (_earlyIdbPromise ? _earlyIdbPromise : idbLruGet(DEFAULT_BENCHY_STABLE_KEY).then(function (hit) {
          if (hit && hit.ab) return hit;
          return resolveBackendFingerprint().then(function (fp) {
            return fp ? idbLruGet(fp + '|default:benchy|standard') : null;
          });
        }));
    _earlyIdbPromise = null;
    idbReady.then(function (idbHit) {
      if (idbHit && idbHit.ab) {
        TelemetryLog('info', '[VIR Cache] HIT (IndexedDB): ' + name + ' (' + fmtMb(idbHit.ab.byteLength) + ')');
        return finishNonBlockingLoad(idbHit.ab, 'idb');
      }
      // Second-tier local client-side cache check: Service Worker MODEL_CACHE (0 network bytes).
      var swCacheCheck = (!virParam && typeof caches !== 'undefined' && caches.open && window.location && window.location.origin)
        ? caches.open(SW_MODEL_CACHE_NAME).then(function (c) {
            return c.match(window.location.origin + '/__tessera_model_cache__/benchy.vir');
          }).then(function (resp) {
            return (resp && resp.ok) ? resp.arrayBuffer() : null;
          }).catch(function () { return null; })
        : Promise.resolve(null);
      return swCacheCheck.then(function (swAb) {
        if (swAb && swAb.byteLength > 0) {
          TelemetryLog('info', '[VIR Cache] HIT (local SW cache): ' + name + ' (' + fmtMb(swAb.byteLength) + ')');
          return finishNonBlockingLoad(swAb, 'sw-cache');
        }
        TelemetryLog('info', '[VIR Cache] MISS: downloading ' + name + '...');
        showLoading('Downloading ' + name + '...');
        return fetchFileWithFallbacks(paths, virParam ? {} : { cache: true }).then(function (r) {
          stage3d('bytes', r.path + ' ' + ((r.buffer && r.buffer.byteLength) || 0) + 'B');
          return finishNonBlockingLoad(r.buffer, 'network');
        });
      });
    }).catch(function (err) {
      // Static / GitHub Pages fallback: if no pre-baked benchy.vir is hosted,
      // automatically slice the cached/bundled 3d_benchy.stl client-side in WASM.
      if (!virParam && sliceBackendMode !== 'server') {
        sliceBackendMode = 'wasm';
        window.__staticClientMode = true;
        TelemetryLog('info', 'native: no pre-baked benchy.vir found; slicing bundled STL client-side in WASM');
        sliceAndLoad(null);
        return;
      }
      showError('Model fetch failed \u2014 tap for details', 'Model fetch failed: ' + fmtErr3d(err));
      TelemetryLog('error', 'native autoload failed: ' + fmtErr3d(err));
      try {
        var full3d = 'Model fetch failed: ' + fmtErr3d(err);
        full3d += ' || stages: ' + stages3d.join(' | ');
        lastErrorFull = full3d;
        TelemetryLog('error', 'native autoload stages: ' + stages3d.join(' | '));
      } catch (fullErr) {}
    });
  }

  // --- Controls: sliders / steps / play / speed / loop / cameras ---
  // CLAIM-1024: slider scrub fires one `input` event per tick (dozens/sec
  // on phone) and each one used to run a full wasm render synchronously.
  // CLAIM-1147: present in the input task. The old rAF hop (CLAIM-1024)
  // deferred every scrub a full frame behind the finger — a touchmove that
  // lands during a busy frame waits ticks before anything presents.
  // viz_set_layer presents synchronously, so same-task flush is strictly
  // fresher; pending values still merge multi-control (layer+intra) input.
  // Pure push-and-spring-back range resolver:
  // - Dragging top ('max') down past anchorMin pushes min down with it;
  //   pulling top back up during the same drag restores min toward anchorMin.
  // - Dragging bottom ('min') up past anchorMax pushes max up with it;
  //   pulling bottom back down during the same drag restores max toward anchorMax.
  function resolveLayerRangeDrag(thumb, targetVal, anchorMin, anchorMax, maxL) {
    var cap = Math.max(0, maxL | 0);
    var v = Math.max(0, Math.min(cap, Math.round(targetVal) || 0));
    var aMin = Math.max(0, Math.min(cap, anchorMin | 0));
    var aMax = Math.max(0, Math.min(cap, anchorMax | 0));
    if (thumb === 'min') {
      return { min: v, max: Math.max(aMax, v) };
    }
    return { min: Math.min(aMin, v), max: v };
  }
  window.__resolveLayerRangeDrag = resolveLayerRangeDrag;

  var pendingLayer = -1, pendingLayerMin = -1, pendingFrac1000 = -1;
  function flushSliders() {
    var lo = pendingLayerMin, hi = pendingLayer, f = pendingFrac1000;
    pendingLayerMin = -1; pendingLayer = -1; pendingFrac1000 = -1;
    if (lo < 0 && hi < 0 && f < 0) return;
    var nextHi = hi < 0 ? curLayer : hi;
    var nextLo = lo < 0 ? Math.min(curLayerMin, nextHi) : Math.min(lo, nextHi);
    setLayerRange(nextLo, nextHi, f < 0 ? undefined : f / 1000);
  }
  function queueSlider(i, f1000, minI) {
    if (minI !== undefined && minI !== null) pendingLayerMin = minI;
    if (i !== undefined && i !== null) pendingLayer = i;
    if (f1000 !== undefined && f1000 !== null) pendingFrac1000 = f1000;
    flushSliders();
  }
  function wireControls() {
    var vs = $('v-layer-slider'), vmin = $('v-layer-min-slider'), intra = $('intralayer-slider');
    var container = $('vertical-layer-slider-container');
    var track = $('v-layer-track-wrap');
    var thumbMax = $('v-layer-thumb-max'), thumbMin = $('v-layer-thumb-min');
    var onLayerInput = function (v) {
      var i = parseInt(v, 10) || 0;
      var next = resolveLayerRangeDrag('max', i, curLayerMin, curLayer, maxLayer);
      queueSlider(next.max, (parseFloat(intra && intra.value) || 1000), next.min);
    };
    var onLayerMinInput = function (v) {
      var i = parseInt(v, 10) || 0;
      var next = resolveLayerRangeDrag('min', i, curLayerMin, curLayer, maxLayer);
      queueSlider(next.max, (parseFloat(intra && intra.value) || 1000), next.min);
    };
    if (vs) vs.addEventListener('input', function (e) { onLayerInput(e.target.value); });
    if (vmin) vmin.addEventListener('input', function (e) { onLayerMinInput(e.target.value); });

    // Dual-thumb pointer drag with push-only (no spring-back) intersection
    if (track) {
      var dragThumb = null, dragPointerId = null, dragAnchorMin = 0, dragAnchorMax = 0, dragStackedStartY = null;
      var clientYToLayer = function (clientY) {
        var r = track.getBoundingClientRect();
        var inset = 8;
        var usable = Math.max(1, r.height - inset * 2);
        var frac = 1 - ((clientY - (r.top + inset)) / usable);
        var clamped = Math.max(0, Math.min(1, frac));
        return Math.round(clamped * Math.max(0, maxLayer));
      };
      var applyDragAt = function (clientY) {
        if (!dragThumb) return;
        var target = clientYToLayer(clientY);
        var next = resolveLayerRangeDrag(dragThumb, target, dragAnchorMin, dragAnchorMax, maxLayer);
        // Push-only (no spring-back): once the dragged thumb pushes the opposite
        // thumb during an uninterrupted drag, ratchet the opposite anchor so
        // reversing direction leaves the pushed thumb where it landed until a
        // new tap/drag starts.
        if (dragThumb === 'min') {
          dragAnchorMax = next.max;
        } else if (dragThumb === 'max') {
          dragAnchorMin = next.min;
        }
        var f1000 = parseFloat(intra && intra.value) || 1000;
        queueSlider(next.max, f1000, next.min);
        syncVerticalLayerBar(dragThumb);
      };
      track.addEventListener('pointerdown', function (e) {
        if (e.button !== undefined && e.button !== 0) return;
        e.preventDefault();
        e.stopPropagation();
        dragAnchorMin = curLayerMin;
        dragAnchorMax = curLayer;
        dragStackedStartY = null;
        var target = clientYToLayer(e.clientY);
        if (e.target === thumbMax) {
          dragThumb = 'max';
        } else if (e.target === thumbMin) {
          dragThumb = 'min';
        } else if (curLayer === curLayerMin) {
          if (target > curLayer) dragThumb = 'max';
          else if (target < curLayerMin) dragThumb = 'min';
          else if (curLayer === 0) dragThumb = 'max';
          else if (curLayer >= maxLayer) dragThumb = 'min';
          else { dragThumb = 'stacked'; dragStackedStartY = e.clientY; }
        } else {
          dragThumb = (Math.abs(target - curLayerMin) < Math.abs(target - curLayer)) ? 'min' : 'max';
        }
        dragPointerId = e.pointerId;
        try { track.setPointerCapture(e.pointerId); } catch (_) {}
        if (container) container.classList.add('dragging');
        if (dragThumb === 'max' && thumbMax) thumbMax.classList.add('dragging');
        if (dragThumb === 'min' && thumbMin) thumbMin.classList.add('dragging');
        if (dragThumb !== 'stacked') applyDragAt(e.clientY);
      });
      track.addEventListener('pointermove', function (e) {
        if (dragPointerId === null || e.pointerId !== dragPointerId) return;
        e.preventDefault();
        if (dragThumb === 'stacked') {
          var dy = e.clientY - dragStackedStartY;
          if (Math.abs(dy) < 2) return;
          dragThumb = dy < 0 ? 'max' : 'min';
          if (dragThumb === 'max' && thumbMax) thumbMax.classList.add('dragging');
          if (dragThumb === 'min' && thumbMin) thumbMin.classList.add('dragging');
        }
        applyDragAt(e.clientY);
      });
      var endDrag = function (e) {
        if (dragPointerId === null || (e && e.pointerId !== undefined && e.pointerId !== dragPointerId)) return;
        try { track.releasePointerCapture(dragPointerId); } catch (_) {}
        dragPointerId = null;
        dragThumb = null;
        dragStackedStartY = null;
        if (container) container.classList.remove('dragging');
        if (thumbMax) thumbMax.classList.remove('dragging');
        if (thumbMin) thumbMin.classList.remove('dragging');
      };
      track.addEventListener('pointerup', endDrag);
      track.addEventListener('pointercancel', endDrag);
      var onThumbKey = function (thumb) {
        return function (e) {
          var d = 0;
          if (e.key === 'ArrowUp' || e.key === 'ArrowRight') d = 1;
          else if (e.key === 'ArrowDown' || e.key === 'ArrowLeft') d = -1;
          else if (e.key === 'PageUp') d = 10;
          else if (e.key === 'PageDown') d = -10;
          else if (e.key === 'Home') d = -maxLayer;
          else if (e.key === 'End') d = maxLayer;
          else return;
          e.preventDefault();
          var base = thumb === 'min' ? curLayerMin : curLayer;
          var next = resolveLayerRangeDrag(thumb, base + d, curLayerMin, curLayer, maxLayer);
          queueSlider(next.max, (parseFloat(intra && intra.value) || 1000), next.min);
          syncVerticalLayerBar(thumb);
        };
      };
      if (thumbMax) thumbMax.addEventListener('keydown', onThumbKey('max'));
      if (thumbMin) thumbMin.addEventListener('keydown', onThumbKey('min'));
    }

    if (intra) intra.addEventListener('input', function (e) {
      if (!W || !ready) return;
      queueSlider(null, (parseFloat(e.target.value) || 0));
    });
    var step = function (d) {
      var t = Math.max(0, Math.min(maxLayer, curLayer + d));
      setLayer(t, 1.0);
    };
    var sn = $('btn-step-next'); if (sn) sn.addEventListener('click', function () { step(1); });
    var sp = $('btn-step-prev'); if (sp) sp.addEventListener('click', function () { step(-1); });

    var playBtn = $('btn-play-pause');
    var setPlaying = function (p) {
      playing = p;
      if (p) { cancelPtSettle(); cancelQualitySettle(); cancelGestureRender(); resetPerfStream(); }
      try { if (W && ready) W.viz_set_playing(p); } catch (_) {}
      if (!p) { resetPerfStream(); restoreFullQuality(true); schedulePtSettle(); }
      if (playBtn) playBtn.innerHTML = p
        ? '<svg width="14" height="14" viewBox="0 0 16 16" fill="currentColor"><rect x="3" y="2" width="3.5" height="12" rx="1"/><rect x="9.5" y="2" width="3.5" height="12" rx="1"/></svg>'
        : '<svg width="14" height="14" viewBox="0 0 16 16" fill="currentColor"><polygon points="4,2 14,8 4,14"/></svg>';
      if (p) { lastT = performance.now(); stopPlayTimer(); playTimer = setTimeout(tick, 0); }
      else stopPlayTimer();
    };
    if (playBtn) playBtn.addEventListener('click', function () { setPlaying(!playing); });
    var loopBtn = $('btn-loop-toggle');
    if (loopBtn && !loopBtn.__nativeWired) {
      loopBtn.__nativeWired = true;
      loopBtn.addEventListener('click', function () {
        looping = !looping;
        loopBtn.classList.toggle('active', looping);
        loopBtn.setAttribute('aria-pressed', looping ? 'true' : 'false');
      });
    }
    var speedBtn = $('btn-speed-toggle'), speedSlider = $('speed-slider');
    var setSpeed = function (v) {
      speed = Math.max(0.1, Math.min(10, v || 1));
      try { if (W && ready) W.viz_set_speed(speed); } catch (_) {}
      if (speedBtn) speedBtn.textContent = (Math.round(speed * 10) / 10) + 'x';
      if (speedSlider) speedSlider.value = String(speed);
    };
    if (speedBtn && speedSlider) {
      var panel = $('speed-slider-panel');
      speedBtn.addEventListener('click', function (e) {
        e.stopPropagation();
        if (!panel) return;
        var showing = panel.style.display !== 'none';
        panel.style.display = showing ? 'none' : 'block';
      });
    }
    if (speedSlider) speedSlider.addEventListener('input', function (e) { setSpeed(parseFloat(e.target.value)); });

    // camera presets: absolute view directions (CLAIM-1154) — set_view +
    // fit (fit_to_bbox preserves yaw/pitch) + present. Falls back to
    // bare fit when the export is missing (older wasm).
    var cams = ['cam-iso', 'cam-dimetric', 'cam-trimetric', 'cam-top', 'cam-front', 'cam-side'];
    cams.forEach(function (id) {
      var el = $(id);
      if (el) el.addEventListener('click', function () {
        var a = camPresetAngles(id);
        try {
          if (W && ready && a && W.viz_camera_set_view) { W.viz_camera_set_view(a[0], a[1]); fitAndPresent(); }
          else fitAndPresent();
        } catch (_) { fitAndPresent(); }
      });
    });

    // Feature Visibility Filter (CLAIM-1154): checkbox state -> feature
    // mask uniform (no instance rebuild; missing boxes default to shown).
    var FILTER_BOXES = [
      ['chk-outer-wall', 'outer'], ['chk-inner-wall', 'inner'],
      ['chk-infill', 'infill'], ['chk-solid-skin', 'skin'],
      ['chk-bridge', 'bridge'], ['chk-overhang', 'overhang'],
      ['chk-support', 'support'], ['chk-travel', 'travel'],
      ['chk-skirt', 'skirt'], ['chk-hole-wall', 'hole'],
      ['chk-aero', 'aero'], ['chk-brick', 'brick']
    ];
    var applyFeatureFilter = function () {
      var st = {};
      FILTER_BOXES.forEach(function (pair) {
        var el = $(pair[0]);
        st[pair[1]] = !el || !!el.checked;
      });
      var nz = $('chk-nozzle-indicator');
      st.nozzle = !nz || !!nz.checked;
      try { if (W && ready && W.viz_set_feature_mask) syncHud(W.viz_set_feature_mask(featureMaskFor(st))); schedulePtSettle(); } catch (_) {}
    };
    FILTER_BOXES.forEach(function (pair) {
      var el = $(pair[0]);
      if (el && !el.__nativeWired) { el.__nativeWired = true; el.addEventListener('change', applyFeatureFilter); }
    });

    // Volumetric Fluid Dynamics & Kinodynamics card (CLAIM-1154): checkbox
    // state -> render flags uniform. The nozzle toggle lives on the mask
    // (bits 13+21), so it funnels through applyFeatureFilter instead.
    var applyRenderFlags = function () {
      var rlOn = isRenderMode();
      if (!rlOn) {
        cancelPtSettle();
        if (perfState.tier > 0) restoreFullQuality(false);
      }
      var g = function (id, dflt) { var el = $(id); return el ? !!el.checked : dflt; };
      var st = {
        volumetric: g('chk-volumetric', true),
        tube: g('chk-tube-shader', true),
        squish: g('chk-squish-droop', true),
        wave: g('chk-wave-stabilizer', false),
        editor: !rlOn,
        realistic: rlOn
      };
      try { if (W && ready && W.viz_set_render_flags) syncHud(W.viz_set_render_flags(renderFlagsFor(st))); schedulePtSettle(); } catch (_) {}
      if (typeof refreshDefectBadge === 'function') refreshDefectBadge();
    };
    var syncTopModeBtn = function (rl) {
      var tb = $('btn-vp-mode-toggle');
      if (!tb) return;
      tb.classList.toggle('active', !!rl);
      tb.setAttribute('aria-pressed', String(!!rl));
      tb.title = rl ? 'Photo mode active — tap for Slicer mode' : 'Slicer mode active — tap for Photo mode';
      var lbl = $('vp-mode-label');
      if (lbl) lbl.textContent = rl ? 'Photo' : 'Slicer';
    };
    var setShadingMode = function (mode) {
      var rl = mode === 'render';
      if (rl === isRenderMode()) { syncTopModeBtn(rl); return; }
      var cadBtn = $('btn-mode-cad'), rndBtn = $('btn-mode-render');
      if (cadBtn) { cadBtn.classList.toggle('active', !rl); cadBtn.setAttribute('aria-pressed', String(!rl)); }
      if (rndBtn) { rndBtn.classList.toggle('active', rl); rndBtn.setAttribute('aria-pressed', String(rl)); }
      syncTopModeBtn(rl);
      applyRenderFlags();
    };
    var cadBtn = $('btn-mode-cad'), rndBtn = $('btn-mode-render'), vpModeBtn = $('btn-vp-mode-toggle');
    if (cadBtn && !cadBtn.__nativeWired) { cadBtn.__nativeWired = true; cadBtn.addEventListener('click', function () { setShadingMode('cad'); }); }
    if (rndBtn && !rndBtn.__nativeWired) { rndBtn.__nativeWired = true; rndBtn.addEventListener('click', function () { setShadingMode('render'); }); }
    if (vpModeBtn && !vpModeBtn.__nativeWired) {
      vpModeBtn.__nativeWired = true;
      vpModeBtn.addEventListener('click', function () { setShadingMode(isRenderMode() ? 'cad' : 'render'); });
      syncTopModeBtn(isRenderMode());
    }
    var sppWrap = $('pt-spp-toggle');
    var sppBtns = sppWrap ? Array.from(sppWrap.querySelectorAll('[data-pt-spp]')) : [];
    var syncSppBtns = function () {
      sppBtns.forEach(function (b) {
        var on = parseInt(b.dataset.ptSpp, 10) === ptSppCap;
        b.classList.toggle('active', on);
        b.setAttribute('aria-pressed', String(on));
      });
    };
    if (sppBtns.length) {
      syncSppBtns();
      sppBtns.forEach(function (b) {
        if (b.__nativeWired) return;
        b.__nativeWired = true;
        b.addEventListener('click', function () {
          var v = parseInt(b.dataset.ptSpp, 10);
          if (!v) return;
          ptSppCap = v;
          try { localStorage.setItem('tessera_pt_spp_cap', String(v)); } catch (_) {}
          syncSppBtns();
          if (isRenderMode()) {
            try { if (W && ready && W.viz_pt_reset) W.viz_pt_reset(); } catch (_) {}
            schedulePtSettle();
          }
        });
      });
    }
    var cmpBtn = $('btn-open-compare-lab');
    if (cmpBtn && !cmpBtn.__nativeWired && typeof window !== 'undefined' && window.CompareLab && window.CompareLab.mountCompareLab) {
      cmpBtn.__nativeWired = true;
      var compareLab = window.CompareLab.mountCompareLab({
        getCanvas: function () { return $('webgl-canvas'); },
        getMode: function () { return isRenderMode() ? 'render' : 'cad'; },
        setMode: function (m) { setShadingMode(m); },
        renderNow: function () {
          try { if (W && ready) { syncHud(W.viz_render_now()); recordFrame(); } } catch (_) {}
        },
        stepPt: function () {
          try {
            if (!W || !ready || !W.viz_pt_step) return null;
            var res = JSON.parse(W.viz_pt_step());
            if (res.presented && res.hud) { syncHud(res.hud); recordFrame(); }
            return res;
          } catch (_) { return null; }
        },
        presentPt: function () {
          try {
            if (W && ready && typeof W.viz_pt_present_now === 'function') {
              return W.viz_pt_present_now() >>> 0;
            }
          } catch (_) {}
          return 0;
        },
        resetPt: function () {
          try { if (W && ready && typeof W.viz_pt_reset === 'function') W.viz_pt_reset(); } catch (_) {}
        },
        cancelPt: function () { cancelPtSettle(); }
      });
      if (compareLab) {
        cmpBtn.addEventListener('click', function () { compareLab.open(); });
      }
    }
    ['chk-volumetric', 'chk-tube-shader', 'chk-squish-droop', 'chk-wave-stabilizer'].forEach(function (id) {
      var el = $(id);
      if (el && !el.__nativeWired) { el.__nativeWired = true; el.addEventListener('change', applyRenderFlags); }
    });
    // Print Oddities (Render mode only): presets + sliders -> W.viz_set_defects.
    var DEFECT_PRESETS = {
      clean: { label: 'Off / Clean', v: [0, 100, 0, 0, 0, 0] },
      mild: { label: 'Mild', v: [22, 72, 12, 24, 20, 10] },
      wet: { label: 'Wet Filament', v: [72, 60, 88, 78, 25, 55] },
      noretract: { label: 'No Retraction', v: [95, 0, 18, 85, 22, 30] }
    };
    var DEFECT_SLIDERS = [
      ['rng-def-string', 'val-def-string', 0],
      ['rng-def-retract', 'val-def-retract', 100],
      ['rng-def-moisture', 'val-def-moisture', 0],
      ['rng-def-zits', 'val-def-zits', 0],
      ['rng-def-ringing', 'val-def-ringing', 0],
      ['rng-def-under', 'val-def-under', 0]
    ];
    var curDefectPreset = 'clean';
    var defectRaf = 0;
    var readDefectPct = function () {
      return DEFECT_SLIDERS.map(function (s) {
        var el = $(s[0]);
        var n = el ? Number(el.value) : s[2];
        return isFinite(n) ? Math.max(0, Math.min(100, Math.round(n))) : s[2];
      });
    };
    var refreshDefectBadge = function () {
      var v = readDefectPct();
      var isClean = v[0] === 0 && v[1] === 100 && v[2] === 0 && v[3] === 0 && v[4] === 0 && v[5] === 0;
      var base = (DEFECT_PRESETS[curDefectPreset] && DEFECT_PRESETS[curDefectPreset].label) || 'Custom';
      if (isClean) base = 'Off / Clean';
      setText('val-defect-preset', (!isClean && !isRenderMode()) ? (base + ' \u00B7 Render') : base);
    };
    var pushDefectsNow = function () {
      var v = readDefectPct();
      refreshDefectBadge();
      try {
        if (W && ready && W.viz_set_defects) {
          syncHud(W.viz_set_defects(v[0] / 100, v[1] / 100, v[2] / 100, v[3] / 100, v[4] / 100, v[5] / 100));
          if (isRenderMode()) { recordFrame(); schedulePtSettle(); }
        }
      } catch (_) {}
    };
    var scheduleDefectPush = function () {
      if (defectRaf) return;
      defectRaf = setTimeout(function () { defectRaf = 0; pushDefectsNow(); }, 16);
    };
    var defGroup = $('defect-preset-group');
    var setDefectButtons = function (key) {
      if (!defGroup) return;
      Array.prototype.forEach.call(defGroup.querySelectorAll('[data-defect]'), function (b) {
        var on = b.getAttribute('data-defect') === key;
        b.classList.toggle('active', on);
        b.setAttribute('aria-pressed', String(on));
      });
    };
    if (defGroup) {
      Array.prototype.forEach.call(defGroup.querySelectorAll('[data-defect]'), function (b) {
        if (b.__nativeWired) return;
        b.__nativeWired = true;
        b.addEventListener('click', function () {
          var key = b.getAttribute('data-defect');
          var p = DEFECT_PRESETS[key];
          if (!p) return;
          curDefectPreset = key;
          setDefectButtons(key);
          DEFECT_SLIDERS.forEach(function (s, idx) {
            var r = $(s[0]);
            if (r) r.value = String(p.v[idx]);
            setText(s[1], p.v[idx] + '%');
          });
          pushDefectsNow();
        });
      });
    }
    DEFECT_SLIDERS.forEach(function (s) {
      var r = $(s[0]);
      if (r && !r.__nativeWired) {
        r.__nativeWired = true;
        r.addEventListener('input', function () {
          var n = Math.max(0, Math.min(100, Math.round(Number(r.value) || 0)));
          setText(s[1], n + '%');
          curDefectPreset = 'custom';
          setDefectButtons('');
          scheduleDefectPush();
        });
      }
    });
    var FOV_VARIANT_COLORS = {
      60: '#f472b6',
      42: '#6ec8ff',
      30: '#3ce87a',
      20: '#c4b5fd',
      0: '#facd41'
    };
    function defaultFovDeg() {
      return 30;
    }
    function setFovUi(deg) {
      var def = defaultFovDeg();
      var raw = Number(deg);
      var d = Math.max(0, Math.min(60, Math.round(isFinite(raw) ? raw : def)));
      var r = $('rng-camera-fov');
      var handleCol = FOV_VARIANT_COLORS[d] || '#eef5ff';
      if (r) {
        r.value = String(d);
        if (r.style && r.style.setProperty) r.style.setProperty('--fov-thumb-color', handleCol);
      }
      var valEl = $('val-camera-fov');
      if (valEl) {
        valEl.textContent = d === 0 ? '0° Ortho' : (d + '°');
        if (valEl.style) valEl.style.color = handleCol;
      }
      var tick = $('fov-default-tick');
      if (tick) {
        if (tick.style) tick.style.top = ((1 - def / 60) * 100).toFixed(2) + '%';
        tick.title = 'Default FOV (' + def + '°)';
      }
    }
    function applyFov(deg) {
      var raw = Number(deg);
      var d = Math.max(0, Math.min(60, Math.round(isFinite(raw) ? raw : defaultFovDeg())));
      setFovUi(d);
      try { if (W && ready && W.viz_set_fov) syncHud(W.viz_set_fov(d)); schedulePtSettle(); } catch (_) {}
    }
    var fovRng = $('rng-camera-fov');
    if (fovRng && !fovRng.__nativeWired) {
      fovRng.__nativeWired = true;
      setFovUi(defaultFovDeg());
      fovRng.addEventListener('input', function () {
        applyFov(Number(fovRng.value));
      });
    }
    var fovResetBtn = $('btn-camera-fov-reset');
    if (fovResetBtn && !fovResetBtn.__nativeWired) {
      fovResetBtn.__nativeWired = true;
      fovResetBtn.addEventListener('click', function () {
        applyFov(defaultFovDeg());
      });
    }
    var fovPresets = document.querySelectorAll('[data-fov-preset]');
    for (var fpI = 0; fpI < fovPresets.length; fpI++) {
      (function (btn) {
        if (btn.__nativeWired) return;
        btn.__nativeWired = true;
        btn.addEventListener('click', function () {
          applyFov(Number(btn.getAttribute('data-fov-preset')));
        });
      })(fovPresets[fpI]);
    }
    var nzBox = $('chk-nozzle-indicator');
    if (nzBox && !nzBox.__nativeWired) { nzBox.__nativeWired = true; nzBox.addEventListener('change', applyFeatureFilter); }

    // file inputs
    var fp = $('file-picker');
    if (fp) fp.addEventListener('change', function (e) {
      var f = e.target.files && e.target.files[0];
      e.target.value = '';
      if (!f) return;
      if (/\.stl$/i.test(f.name || '')) {
        sliceAndLoad(f);
        return;
      }
      showLoading('Loading ' + f.name + '...');
      f.arrayBuffer().then(function (buf) {
        Promise.resolve(loadBytesAsModel(f.name, buf)).catch(function (err) { showError('Load failed \u2014 tap for details', 'Load failed: ' + err.message); TelemetryLog('error', 'native load failed: ' + fmtErr3d(err)); });
      }).catch(function (err) { showError('Load failed \u2014 tap for details', 'Load failed: ' + err.message); TelemetryLog('error', 'native load failed: ' + fmtErr3d(err)); });
    });
    var bl = $('btn-load-benchy-vir');
    if (bl) bl.addEventListener('click', function () { autoload(); });

    // --- heatmap render modes: bake per-instance heat colors via
    // viz_set_color_mode(mode, amb_c, noz_c) + repaint legend/HUD.
    // Mode keys mirror the legacy viewer (viewer/main.js).
    var HEAT_MODES = ['role', 'speed', 'thermal', 'fan', 'height', 'acceleration', 'healing', 'pressure'];
    var updateLegendUI = function (mode) {
      var bar = $('color-legend-bar');
      var minL = $('legend-min'), midL = $('legend-mid'), maxL = $('legend-max');
      var hudMode = $('hud-render-mode');
      if (!bar || !minL || !midL || !maxL) return;
      var ambEl = $('input-ambient-temp'), nozEl = $('input-nozzle-temp');
      var amb = ambEl ? ambEl.value : '25', noz = nozEl ? nozEl.value : '215';
      switch (mode) {
        case 'speed':
          bar.style.background = 'linear-gradient(to right, #00d2ff, #00ff73, #ffe600, #ff0055)';
          minL.textContent = '0 mm/s'; midL.textContent = '150 mm/s'; maxL.textContent = '300 mm/s';
          break;
        case 'thermal':
          bar.style.background = 'linear-gradient(to right, #1b35ff, #00d4ff, #ffe600, #ff2200)';
          minL.textContent = amb + '\u00B0C (Ambient)';
          midL.textContent = Math.round((parseInt(amb, 10) + parseInt(noz, 10)) / 2) + '\u00B0C';
          maxL.textContent = noz + '\u00B0C (Melt)';
          break;
        case 'fan':
          bar.style.background = 'linear-gradient(to right, #334466, #33bbff, #00ffff)';
          minL.textContent = '0% (Off)'; midL.textContent = '50%'; maxL.textContent = '100% (255 PWM)';
          break;
        case 'height':
          bar.style.background = 'linear-gradient(to right, #ff0000, #ffff00, #00ff00, #00ffff, #0000ff)';
          minL.textContent = 'Z: 0 mm'; midL.textContent = 'Z: 25 mm'; maxL.textContent = 'Z: 50+ mm';
          break;
        case 'acceleration':
          bar.style.background = 'linear-gradient(to right, #00ffaa, #ffdd00, #ff0055)';
          minL.textContent = '0 mm\u00B3/s'; midL.textContent = '12 mm\u00B3/s'; maxL.textContent = '25 mm\u00B3/s';
          break;
        case 'healing':
          bar.style.background = 'linear-gradient(to right, #ff2222, #ff9900, #22dd55, #00ffff)';
          minL.textContent = '0.0 (Cold Seam)'; midL.textContent = '0.50'; maxL.textContent = '1.0 (Full Reptation Weld)';
          break;
        case 'pressure':
          bar.style.background = 'linear-gradient(to right, #1b35ff, #00d4ff, #ffe600, #ff0055, #d900ff)';
          minL.textContent = '0 MPa (B=1.00)'; midL.textContent = '9 MPa (B=1.12)'; maxL.textContent = '18 MPa (B=1.25+)';
          break;
        case 'role':
        default:
          mode = 'role';
          bar.style.background = 'linear-gradient(to right, #e06c75, #61afef, #98c379, #e5c07b, #56b6c2)';
          minL.textContent = 'Outer Wall'; midL.textContent = 'Inner Wall / Infill'; maxL.textContent = 'Bridge / Skin';
          break;
      }
      var labels = { role: 'Feature Type', speed: 'Toolhead Velocity', thermal: '1D Thermal Dissipation', fan: 'Cooling Blower Speed', height: 'Z-Elevation Ramp', acceleration: 'Volumetric Extrusion Flow', healing: 'De Gennes Weld Healing Index (Dh)', pressure: 'Backpressure & Barus Die Swell' };
      if (hudMode) hudMode.textContent = labels[mode] || labels.role;
    };
    var curHeatMode = 'role';
    var applyHeatMode = function (mode) {
      curHeatMode = HEAT_MODES.indexOf(mode) >= 0 ? mode : 'role';
      var amb = parseFloat(($('input-ambient-temp') || {}).value);
      var noz = parseFloat(($('input-nozzle-temp') || {}).value);
      if (!isFinite(amb)) amb = 25; if (!isFinite(noz)) noz = 215;
      try {
        if (W && ready && W.viz_set_color_mode) W.viz_set_color_mode(HEAT_MODES.indexOf(curHeatMode), amb, noz);
      } catch (_) {}
      var btns = document.querySelectorAll('.btn-mini[data-mode]');
      for (var i = 0; i < btns.length; i++) btns[i].classList.toggle('active', btns[i].getAttribute('data-mode') === curHeatMode);
      updateLegendUI(curHeatMode);
    };
    var heatBtns = document.querySelectorAll('.btn-mini[data-mode]');
    for (var hi = 0; hi < heatBtns.length; hi++) {
      (function (btn) {
        btn.addEventListener('click', function () { applyHeatMode(btn.getAttribute('data-mode')); });
      })(heatBtns[hi]);
    }
    var ambInput = $('input-ambient-temp'), nozInput = $('input-nozzle-temp');
    if (ambInput) ambInput.addEventListener('change', function () { applyHeatMode(curHeatMode); });
    if (nozInput) nozInput.addEventListener('change', function () { applyHeatMode(curHeatMode); });

    window.__nativeCtl = { setPlaying: setPlaying, setSpeed: setSpeed, step: step, setLayer: setLayer, renderNow: renderNow };
  }

  // --- pointer gestures -> viz_camera_* (drag orbit, wheel zoom, pinch, pan) ---
  // Legacy parity (viewer/main.js): ONE finger ROTATE, TWO fingers DOLLY_PAN
  // (centroid pan + spread zoom together), rotateSpeed/zoomSpeed 1.4,
  // dampingFactor 0.35 fling. Three regressions are fixed here: (1) the old code
  // did zoom-only on two fingers so touch lost pan; (2) finger-count
  // transitions (1<->2) reused a stale anchor so the camera jumped. The
  // `reanchor` flag drops the first delta after every transition and
  // re-baselines spread + centroid. (3) Incremental centroid deltas fought
  // simultaneous zoom, so the pan is now ANCHORED: touchdown casts the
  // midpoint ray and each move glues that world point back under the
  // midpoint. One-finger release starts a short
  // inertia glide (per-frame retain 0.90 ≈ legacy damping settle) that any
  // new pointerdown cancels.
  var ZOOM_SPEED = 1.4;
  var INERTIA_RETAIN = 0.90;
  function wireGestures() {
    if (!canvas) return;
    var pointers = new Map();
    var lastSpread = 0, lastCx = 0, lastCy = 0, reanchor = false;
    var velX = 0, velY = 0, lastMoveT = 0, inertiaTimer = 0;
    var tapCand = null, tapMulti = false; // tap-to-pivot candidate + multi-touch flag
    var stopInertia = function () {
      if (inertiaTimer) { clearTimeout(inertiaTimer); inertiaTimer = 0; }
      inertiaActive = false;
      velX = 0; velY = 0;
    };
    var spreadCentroid = function () {
      var p = Array.from(pointers.values());
      return {
        d: Math.hypot(p[0].x - p[1].x, p[0].y - p[1].y),
        cx: (p[0].x + p[1].x) / 2, cy: (p[0].y + p[1].y) / 2
      };
    };
    // Midpoint in NDC (y-up) + viewport aspect for the anchor-pan exports.
    var pinchNdc = function (x, y) {
      var r = canvas.getBoundingClientRect();
      var w = Math.max(1, r.width), h = Math.max(1, r.height);
      return { nx: ((x - r.left) / w) * 2 - 1, ny: -(((y - r.top) / h) * 2 - 1), aspect: w / h };
    };
    // Cast the gesture anchor through the midpoint (touchdown + every
    // finger-count re-baseline). False when the wasm build lacks the
    // exports, so the caller can fall back to incremental deltas.
    var anchorPinch = function (cx, cy) {
      try {
        if (!W || !W.viz_camera_pinch_begin) return false;
        var b = pinchNdc(cx, cy);
        W.viz_camera_pinch_begin(b.nx, b.ny, b.aspect);
        return true;
      } catch (_) { return false; }
    };
    var movePinch = function (cx, cy) {
      try {
        if (!W || !W.viz_camera_pinch_move) return false;
        var b = pinchNdc(cx, cy);
        W.viz_camera_pinch_move(b.nx, b.ny, b.aspect);
        return true;
      } catch (_) { return false; }
    };
    canvas.style.touchAction = 'none';
    canvas.addEventListener('pointerdown', function (e) {
      stopInertia();
      cancelQualitySettle();
      try { canvas.setPointerCapture(e.pointerId); } catch (_) {}
      pointers.set(e.pointerId, { x: e.clientX, y: e.clientY, button: e.button, shift: e.shiftKey });
      activePointers = pointers.size;
      if (activePointers === 1) {
        resetPerfStream();
        if (performance.now() - lastActivityMs > 4000) probeRefreshRate();
      }
      if (pointers.size === 1) {
        // First finger: arm the tap-to-pivot candidate (legacy tap picks the
        // bead under the finger and retargets the orbit pivot there).
        tapCand = { id: e.pointerId, x: e.clientX, y: e.clientY, t: performance.now() };
        tapMulti = false;
      } else {
        tapMulti = true; tapCand = null; // any 2nd finger cancels the tap
      }
      if (pointers.size === 2) {
        var sc = spreadCentroid();
        lastSpread = sc.d; lastCx = sc.cx; lastCy = sc.cy;
        reanchor = true; // drop first delta: anchors predate the 2nd finger
        anchorPinch(sc.cx, sc.cy); // ray-cast midpoint anchor (relative pan)
      }
      lastMoveT = performance.now();
    });
    var onPointerMove = function (e) {
      if (!pointers.has(e.pointerId) || !W || !ready) return;
      // Anchor deltas (movementX is mouse-only; touch reports 0 on phones).
      var prevA = pointers.get(e.pointerId);
      var adx = e.clientX - prevA.x, ady = e.clientY - prevA.y;
      if (!reanchor && adx === 0 && ady === 0) return;
      pointers.set(e.pointerId, { x: e.clientX, y: e.clientY, button: prevA.button, shift: e.shiftKey });
      if (tapCand && (Math.abs(e.clientX - tapCand.x) > 8 || Math.abs(e.clientY - tapCand.y) > 8)) {
        tapCand = null; // finger walked: a drag, not a tap (8px slop)
      }
      if (reanchor) {
        // Re-baseline after a finger-count transition instead of applying a
        // delta against a stale anchor (the camera-jump bug).
        if (pointers.size === 2) {
          var sc0 = spreadCentroid();
          lastSpread = sc0.d; lastCx = sc0.cx; lastCy = sc0.cy;
          anchorPinch(sc0.cx, sc0.cy); // re-cast anchor, never reuse a stale one
        }
        reanchor = false;
        lastMoveT = performance.now();
        return;
      }
      try {
        if (pointers.size === 2) {
          // TWO-finger DOLLY_PAN, anchored: spread zooms about the target,
          // then the target re-seats so the gesture-start world point stays
          // glued under the midpoint (relative coords from the initial
          // touch rays - simultaneous zoom cannot corrupt the pan scale).
          var sc = spreadCentroid();
          if (lastSpread > 0 && sc.d > 0 && sc.d !== lastSpread) {
            var ratio = Math.pow(lastSpread / sc.d, ZOOM_SPEED);
            userMovedCamera = true;
            if (W.viz_camera_zoom_by_ratio) W.viz_camera_zoom_by_ratio(ratio);
            else W.viz_camera_zoom((sc.d - lastSpread) / 120);
          }
          if (!movePinch(sc.cx, sc.cy)) {
            // Old wasm without the anchor exports: incremental fallback.
            var dx = sc.cx - lastCx, dy = sc.cy - lastCy;
            if (dx !== 0 || dy !== 0) W.viz_camera_pan(dx, dy, canvas.height || 400);
          }
          lastSpread = sc.d; lastCx = sc.cx; lastCy = sc.cy;
          scheduleGestureRender();
        } else if (e.shiftKey || e.button === 2) {
          userMovedCamera = true;
          W.viz_camera_pan(adx, ady, canvas.height || 400);
          scheduleGestureRender();
        } else {
          // Single-finger orbit; velocity normalized to px per 60 Hz frame.
          var now = performance.now();
          var dt = Math.max(1, now - lastMoveT);
          lastMoveT = now;
          userMovedCamera = true;
          W.viz_camera_drag(adx, ady);
          velX = adx * 16.667 / dt; velY = ady * 16.667 / dt;
          scheduleGestureRender();
        }
      } catch (err) {}
    };
    canvas.addEventListener('pointermove', onPointerMove);
    if (hasRawPointer) {
      // High-rate mid-frame touch samples feed the pre-rAF JIT launch window directly.
      canvas.addEventListener('pointerrawupdate', onPointerMove, { passive: true });
    }
    var up = function (e) {
      // Tap-to-pivot: single-finger press+release, <8px walk (tracked above),
      // <400ms hold, no second finger, pointerup only (cancel never pivots).
      var isTapRelease = (e.type === 'pointerup' && tapCand && !tapMulti
        && e.pointerId === tapCand.id && pointers.size === 1 && pointers.has(e.pointerId));
      var tapDt = isTapRelease ? performance.now() - tapCand.t : 0;
      var tapX = isTapRelease ? e.clientX : 0, tapY = isTapRelease ? e.clientY : 0;
      tapCand = null;
      if (isTapRelease && tapDt < 400 && W && ready) {
        try {
          var rect = canvas.getBoundingClientRect();
          var nx = ((tapX - rect.left) / rect.width) * 2 - 1;
          var ny = -(((tapY - rect.top) / rect.height) * 2 - 1);
          var hit = W.viz_pick(0, nx, ny);
          if (hit && hit !== 'null') {
            var c = hit.split(',');
            W.viz_camera_set_target(parseFloat(c[0]), parseFloat(c[1]), parseFloat(c[2]));
            recordFrame();
          }
        } catch (_) {}
      }
      var wasTwo = pointers.size === 2;
      pointers.delete(e.pointerId);
      activePointers = pointers.size;
      lastSpread = 0;
      if (wasTwo && pointers.size === 1) reanchor = true; // 2->1: stale anchor
      if (pointers.size === 0 && !wasTwo) {
        // 1-finger release with fling velocity: refresh-rate-independent inertia
        // glide matching INERTIA_RETAIN per 60 Hz frame across 60/90/120/144 Hz.
        var vx = velX, vy = velY;
        velX = 0; velY = 0;
        if (Math.hypot(vx, vy) > 0.5) {
          inertiaActive = true;
          var lastStepT = performance.now();
          var inertiaDelayMs = function () {
            return Math.max(4, Math.round(1000 / (detectedHz || 60)));
          };
          var step = function () {
            inertiaTimer = 0;
            if (!W || !ready) { inertiaActive = false; return; }
            var tNow = performance.now();
            var stepScale = Math.max(1, Math.min(50, tNow - lastStepT)) / 16.667;
            lastStepT = tNow;
            try {
              W.viz_camera_drag(vx * stepScale, vy * stepScale);
              if (!playing && !isGpuBusy(tNow)) {
                renderNow();
                recordPerfSample(tNow, Math.max(lastCpuMs, lastBucketGpuMs), true, false);
              }
            } catch (_) {}
            var damp = Math.pow(INERTIA_RETAIN, stepScale);
            vx *= damp; vy *= damp;
            if (Math.hypot(vx, vy) > 0.5) inertiaTimer = setTimeout(step, inertiaDelayMs());
            else { inertiaActive = false; resetPerfStream(); scheduleQualitySettle(); }
          };
          inertiaTimer = setTimeout(step, inertiaDelayMs());
        } else {
          resetPerfStream();
          scheduleQualitySettle();
        }
      } else if (pointers.size === 0) {
        resetPerfStream();
        scheduleQualitySettle();
      }
    };
    canvas.addEventListener('pointerup', up);
    canvas.addEventListener('pointercancel', up);
    canvas.addEventListener('wheel', function (e) {
      e.preventDefault();
      if (!W || !ready) return;
      userMovedCamera = true;
      try { W.viz_camera_zoom(-e.deltaY / 120); scheduleGestureRender(); } catch (_) {}
    }, { passive: false });
    canvas.addEventListener('contextmenu', function (e) { e.preventDefault(); });
  }

  // --- rAF playback loop: viz_tick advances time, HUD syncs DOM ---
  function tick() {
    playTimer = 0;
    if (!playing) return;
    cancelGestureRender();
    var tNow = performance.now();
    var frameBudgetMs = 1000 / (detectedHz || 60);
    if (!W || !ready || (typeof document !== 'undefined' && document.hidden) || isGpuBusy(tNow)) {
      playTimer = setTimeout(tick, Math.max(4, Math.round(frameBudgetMs)));
      return;
    }
    var dt = Math.min(0.05, (tNow - lastT) / 1000 || 0.016);
    lastT = tNow;
    var cpuMs = 0;
    try {
      var cpuT0 = performance.now();
      var hud = W.viz_tick(dt); // raw dt: Rust viz_set_speed owns scaling (CLAIM-1002: dt*speed here squared it)
      syncHud(hud);
      recordFrame();
      cpuMs = performance.now() - cpuT0;
      recordPerfSample(tNow, Math.max(cpuMs, lastBucketGpuMs), true, false);
    } catch (err) {}
    if (playing) {
      playTimer = setTimeout(tick, Math.max(1, Math.round(frameBudgetMs - cpuMs)));
    }
  }

  function wireResize() {
    // CLAIM-1003: ResizeObserver fires continuously during rotate (RO-loop
    // storms in client.log); each viz_resize reconfigures the surface +
    // reallocates depth + rebuilds panels. Never send identical dims twice
    // (Rust also early-outs, this avoids the wasm round-trip entirely).
    var sz = function () {
      // CLAIM-1019: sendViewportSize owns the dedup AND only stamps
      // lastSentW/H on a successful viz_resize. The old path stamped
      // BEFORE the wasm call inside a swallowed try/catch, so one
      // transient viz_resize throw shadowed the new box forever and
      // full->split wedged at the stale surface size.
      var s = sizeCanvas();
      sendViewportSize(s);
    };
    window.addEventListener('resize', sz);
    window.addEventListener('resize', function () { scheduleRefreshProbe(400); });
    window.addEventListener('orientationchange', function () { setTimeout(sz, 200); scheduleRefreshProbe(500); });
    // CLAIM-1013: the phone URL bar showing/hiding changes dvh WITHOUT a
    // window resize, so the split-layout box (50dvh) drifts after every sync
    // path has settled. visualViewport tracks exactly that; sz() dedups, so
    // settled states cost nothing and drifted states re-converge for free.
    try {
      if (window.visualViewport && window.visualViewport.addEventListener) {
        window.visualViewport.addEventListener('resize', sz);
      }
    } catch (_) {}
    if (window.ResizeObserver && container) {
      var ro = new ResizeObserver(function () { sz(); });
      ro.observe(container);
    }
  }

  var gpuLostPending = false;
  function rePresentForeground() {
    // CLAIM-1140: foreground re-present (ports the CLAIM-923 contract from the
    // retired v1 main.js to the native wgpu backend). After minimize/restore
    // the compositor may drop the drawing buffer; the rAF loop is throttled
    // while hidden and tick() early-outs when paused, so restore the surface
    // and force one synchronous present here instead of waiting for input.
    if (gpuLostPending && !document.hidden) {
      gpuLostPending = false;
      try {
        var last = Number(sessionStorage.getItem('vectra_gpu_reload_ts') || '0');
        var now = Date.now();
        if (now - last >= 5000) {
          sessionStorage.setItem('vectra_gpu_reload_ts', String(now));
          showLoading('GPU context lost — reconnecting...');
          setTimeout(function () { window.location.reload(); }, 150);
          return;
        }
      } catch (_) {}
    }
    cancelGestureRender();
    lastBucketGpuMs = 0;
    try { if (W && ready && W.viz_reset_pacer) W.viz_reset_pacer(); } catch (_) {}
    try { var s = sizeCanvas(); sendViewportSize(s); } catch (_) {}
    try { if (W && ready) { var hud = W.viz_tick(0); syncHud(hud); recordFrame(); } } catch (_) {}
    try { scheduleRefreshProbe(150); } catch (_) {}
  }

  function wireForeground() {
    document.addEventListener('visibilitychange', function () {
      if (!document.hidden) {
        rePresentForeground();
        if (isRenderMode()) schedulePtSettle();
      } else if (ptActiveLoop && isRenderMode()) {
        schedulePtSettle();
      }
    });
    window.addEventListener('pageshow', function () { rePresentForeground(); });
    window.addEventListener('vectra-gpu-lost', function () {
      gpuLostPending = true;
      cancelGestureRender();
      lastBucketGpuMs = 0;
      try { if (W && ready && W.viz_reset_pacer) W.viz_reset_pacer(); } catch (_) {}
      showLoading('GPU context lost — reconnecting...');
      if (!document.hidden) rePresentForeground();
    });
  }

  // --- STL slice flow (DOM + fetch only; no THREE) ---
  function estLayerCount(zMin, zMax, h) {
    if (!(h > 0)) return 0;
    return Math.max(1, Math.ceil((zMax - zMin) / h));
  }
  function parseStlZBounds(buf) {
    try {
      var dv = new DataView(buf);
      if (dv.byteLength < 84) return null;
      var n = dv.getUint32(80, true);
      var zMin = Infinity, zMax = -Infinity;
      var off = 84;
      for (var i = 0; i < n && off + 50 <= dv.byteLength; i++) {
        for (var v = 0; v < 3; v++) {
          // vertex v starts at off+12 (past the 12B normal); z is +8 in.
          var z = dv.getFloat32(off + 12 + v * 12 + 8, true);
          if (z < zMin) zMin = z;
          if (z > zMax) zMax = z;
        }
        off += 50;
      }
      if (!isFinite(zMin)) return null;
      return { zMin: zMin, zMax: zMax };
    } catch (_) { return null; }
  }
  function fmtInt(n) {
    if (n === null || n === undefined || !isFinite(n)) return '?';
    try { return Math.round(n).toLocaleString('en-US'); } catch (_) { return String(Math.round(n)); }
  }
  // Client-side STL mesh metrics (instant, before the server replies):
  // tris + welded unique verts + unique edges from the uploaded bytes.
  // Binary path welds on raw float32 bits (no float parsing); capped so a
  // huge upload stays responsive — past the cap counts flag approx.
  function parseStlMeshStats(buf) {
    try {
      var dv = new DataView(buf);
      if (dv.byteLength < 84) return null;
      var head = '';
      for (var k = 0; k < 5; k++) head += String.fromCharCode(dv.getUint8(k));
      var isAscii = head.toLowerCase() === 'solid' && (function () {
        var probe = '';
        for (var p = 0; p < Math.min(512, dv.byteLength); p++) probe += String.fromCharCode(dv.getUint8(p));
        return probe.toLowerCase().indexOf('facet') >= 0;
      })();
      if (isAscii) {
        var txt = new TextDecoder('ascii').decode(new Uint8Array(buf.slice(0, Math.min(buf.byteLength, 64 * 1024 * 1024))));
        var tris = (txt.match(/facet\s+normal/gi) || []).length;
        if (!tris) return null;
        var vs = {}, vn = 0, approx = false;
        var re = /vertex\s+(\S+)\s+(\S+)\s+(\S+)/gi, m;
        while ((m = re.exec(txt)) !== null) {
          var key = m[1] + ',' + m[2] + ',' + m[3];
          if (!vs[key]) { vs[key] = 1; if (++vn >= 1048576) { approx = true; break; } }
        }
        return { format: 'ascii', tris: tris, verts: vn, edges: approx ? null : vn + tris - 2, watertight: null, approx: approx };
      }
      var n = dv.getUint32(80, true);
      if (!(n > 0) || 84 + n * 50 > dv.byteLength) return null;
      // Large meshes stay on the server path (authoritative + off-thread):
      // a full main-thread weld of benchy-scale freezes the UI for seconds.
      if (n > 60000) return null;
      var v2i = {}, vc = 0, edges = {}, ec = 0, eapprox = false;
      var off = 84 + 12; // skip 80B header + u32 count; per facet skip 12B normal
      for (var i = 0; i < n; i++) {
        var idx = [];
        for (var v = 0; v < 3; v++) {
          var b0 = dv.getUint32(off + v * 12, true), b1 = dv.getUint32(off + v * 12 + 4, true), b2 = dv.getUint32(off + v * 12 + 8, true);
          var vk = b0 + ':' + b1 + ':' + b2;
          var j = v2i[vk];
          if (j === undefined) {
            if (vc >= 1048576) { eapprox = true; break; }
            j = vc; v2i[vk] = vc++;
          }
          idx.push(j);
        }
        if (eapprox) break;
        for (var e = 0; e < 3; e++) {
          var u = idx[e], w = idx[(e + 1) % 3];
          var ek = u < w ? u + '_' + w : w + '_' + u;
          if (!edges[ek]) { edges[ek] = 1; ec++; if (ec >= 3145728) { eapprox = true; break; } }
        }
        if (eapprox) break;
        off += 50;
      }
      return { format: 'binary', tris: n, verts: vc, edges: ec, watertight: null, approx: eapprox };
    } catch (_) { return null; }
  }
  // Stamp mesh metrics across the slicer details dropdown (#hud-details).
  // `mesh` matches the server's stl_mesh_stats shape; null clears to '-'.
  var lastMeshStats = null;
  var BUNDLED_BENCHY_MESH = { format: 'binary STL', tris: 225706, verts: 112569, edges: 337998, watertight: true };
  function setMeshStats(mesh) {
    lastMeshStats = mesh || null;
    var tris = mesh && mesh.tris != null ? fmtInt(mesh.tris) : '-',
        verts = mesh && mesh.verts != null ? fmtInt(mesh.verts) : '-',
        edges = mesh && mesh.edges != null ? fmtInt(mesh.edges) : '-';
    var topo = '-';
    if (mesh) {
      var wt = mesh.watertight === true ? 'closed' : mesh.watertight === false ? 'open' : '';
      topo = wt && mesh.format ? (wt + ' · ' + mesh.format) : (wt || mesh.format || 'mesh');
      if (mesh.approx) topo += ' (~)';
    }
    setText('hud-mesh-tris', tris);
    setText('hud-mesh-verts', verts);
    setText('hud-mesh-edges', edges);
    setText('hud-mesh-topo', topo);
  }

  function streamSliceProgress(job, label) {
    return new Promise(function (resolve, reject) {
      var es = new EventSource('/api/slice/progress?job=' + encodeURIComponent(job));
      es.onmessage = function (e) {
        var ev;
        try { ev = JSON.parse(e.data); } catch (_) { return; }
        try {
          if (ev.event === 'progress') showLoading('Slicing ' + label + '\n' + (ev.message || (ev.pct + '%')));
          else if (ev.event === 'log') showLoading(ev.message || ('Slicing ' + label));
          else if (ev.event === 'complete') { es.close(); resolve(ev); }
          else if (ev.event === 'error') { es.close(); reject(new Error(ev.error || 'slice error')); }
        } catch (err) { es.close(); reject(err); }
      };
      es.onerror = function () { /* server closes after terminal */ };
    });
  }

  // Client-side LRU cache of sliced .vir ArrayBuffers keyed by
  // (cli_fingerprint, model_key, gyroid_mode) so switching back to an
  // already-sliced mode skips the multi-MB network download completely.
  var CLIENT_SLICE_LRU_MAX = 6;
  var clientSliceLru = new Map();
  var lastCliFp = null;
  function clientLruGet(key) {
    if (!clientSliceLru.has(key)) return null;
    var val = clientSliceLru.get(key);
    clientSliceLru.delete(key);
    clientSliceLru.set(key, val);
    return val;
  }
  function clientLruPut(key, val) {
    if (!key || !val || !val.ab) return;
    if (clientSliceLru.has(key)) clientSliceLru.delete(key);
    clientSliceLru.set(key, val);
    while (clientSliceLru.size > CLIENT_SLICE_LRU_MAX) {
      var oldest = clientSliceLru.keys().next().value;
      clientSliceLru.delete(oldest);
    }
  }

  var activeSliceSeq = 0;
  var activeSliceJobId = null;
  var activeSliceEs = null;

  function cancelActiveSlice() {
    cancelWasmSlicerWorker();
    if (activeSliceEs) {
      try { activeSliceEs.close(); } catch (_) {}
      activeSliceEs = null;
    }
    if (activeSliceJobId) {
      var oldId = activeSliceJobId;
      activeSliceJobId = null;
      try { fetch('/api/slice/cancel?job=' + encodeURIComponent(oldId), { method: 'POST' }).catch(function () {}); } catch (_) {}
    }
  }

  function sliceAndLoad(file) {
    cancelActiveSlice();
    var mySeq = ++activeSliceSeq;
    var label = file ? file.name : 'benchy.stl (server default)';
    var isInPlace = !!(pendingPreserveView && pendingPreserveView.preserveView);
    var gmEl0 = $('sel-gyroid-saddle');
    var gm0 = (gmEl0 && gmEl0.value) ? gmEl0.value : 'standard';
    var modelKey0 = file ? ('file:' + file.name + ':' + file.size + ':' + file.lastModified) : 'default:benchy';
    var t0 = performance.now();
    // Instant (<5ms) GPU+Model LRU hit inside WASM: zero network wait, zero
    // .vir re-parse, zero tube re-sweep, zero GPU buffer upload.
    if (lastCliFp && W && W.viz_cache_activate) {
      var fastKey = lastCliFp + '|' + modelKey0 + '|' + gm0;
      try {
        var fastRes = JSON.parse(W.viz_cache_activate(0, fastKey));
        if (fastRes && fastRes.hit) {
          syncHudFromLoad(fastRes.hud || '');
          var dtFast = ((performance.now() - t0) / 1000).toFixed(3);
          recordSliceDuration(dtFast, 'Tessera (GPU cache)');
          TelemetryLog('info', 'native GPU-LRU hit ' + label + ' (' + gm0 + ') in ' + dtFast + 's');
          return;
        }
      } catch (_) {}
    }
    showLoading(isInPlace ? ('Updating ' + label + ' (' + gm0 + ')...') : ('Slicing ' + label + '...'));
    var cacheKey = null;
    ((sliceBackendMode === 'wasm' || isStaticPagesHost())
      ? Promise.resolve({ __wasmMode: true })
      : fetch('/api/slice/status').then(function (r) {
          if (!r || !r.ok) return { __wasmMode: true };
          return r.json().then(function (j) {
            if (j && (j.cli_fingerprint || j.ready || j.layer_height_mm)) {
              sliceBackendMode = 'server';
              return j;
            }
            return { __wasmMode: true };
          });
        }).catch(function () { return { __wasmMode: true }; })
    ).then(function (status) {
      var useWasmSlicer = !!(status && status.__wasmMode);
      if (useWasmSlicer) {
        sliceBackendMode = 'wasm';
        window.__staticClientMode = true;
      }
      var h = status.layer_height_mm || 0.228;
      var cliFp = useWasmSlicer ? ('wasm-' + (staticBuildTag || 'v1')) : (status.cli_fingerprint || lastCliFp || 'unknown');
      if (status.cli_fingerprint) lastCliFp = status.cli_fingerprint;
      var modelKey = modelKey0;
      cacheKey = cliFp + '|' + modelKey + '|' + gm0;
      if (W && W.viz_cache_activate) {
        try {
          var gpuRes = JSON.parse(W.viz_cache_activate(0, cacheKey));
          if (gpuRes && gpuRes.hit) {
            syncHudFromLoad(gpuRes.hud || '');
            var dtGpu = ((performance.now() - t0) / 1000).toFixed(3);
            recordSliceDuration(dtGpu, 'Tessera (GPU cache)');
            return { __clientCacheHit: true };
          }
        } catch (_) {}
      }
      var hit = clientLruGet(cacheKey);
      if (hit) {
        if (isInPlace) showLoading('Switching to cached ' + gm0 + '...');
        loadBytesAsModel(hit.outName, hit.ab);
        try { if (W && W.viz_cache_tag_slot) W.viz_cache_tag_slot(0, cacheKey); } catch (_) {}
        try { window.lastSliceVir = { name: hit.outName, blob: new Blob([hit.ab]) }; } catch (_) {}
        var sbHit = $('btn-save-vir');
        if (sbHit) sbHit.disabled = false;
        var dtHit = ((performance.now() - t0) / 1000).toFixed(2);
        recordSliceDuration(dtHit, 'Tessera (cached)');
        TelemetryLog('info', 'native client-LRU hit ' + label + ' (' + gm0 + ') in ' + dtHit + 's');
        return { __clientCacheHit: true };
      }
      return idbLruGet(cacheKey).then(function (idbHit) {
        if (idbHit && idbHit.ab) {
          if (mySeq !== activeSliceSeq) return { __superseded: true };
          if (isInPlace) showLoading('Loading local cached ' + gm0 + '...');
          clientLruPut(cacheKey, idbHit);
          loadBytesAsModel(idbHit.outName, idbHit.ab);
          try { if (W && W.viz_cache_tag_slot) W.viz_cache_tag_slot(0, cacheKey); } catch (_) {}
          try { window.lastSliceVir = { name: idbHit.outName, blob: new Blob([idbHit.ab]) }; } catch (_) {}
          var sbIdb = $('btn-save-vir');
          if (sbIdb) sbIdb.disabled = false;
          var dtIdb = ((performance.now() - t0) / 1000).toFixed(2);
          recordSliceDuration(dtIdb, 'Tessera (local cache)');
          TelemetryLog('info', 'native IDB-LRU hit ' + label + ' (' + gm0 + ') in ' + dtIdb + 's');
          return { __clientCacheHit: true };
        }
        var name = 'benchy.stl', buf = undefined;
        var chain = Promise.resolve();
        if (file) {
          name = file.name;
          chain = file.arrayBuffer().then(function (ab) {
            buf = ab;
            // Cache user-dropped STL in IndexedDB for instant offline/re-slice iterations.
            idbStlPut(modelKey, name, ab);
            TelemetryLog('info', '[STL Cache] Saved user STL to IndexedDB: ' + name + ' (' + fmtMb(ab.byteLength) + ')');
            try { setMeshStats(parseStlMeshStats(ab)); } catch (_) {}
            return { zb: parseStlZBounds(ab), name: name, ab: ab };
          });
        } else if (useWasmSlicer) {
          chain = fetchBundledStl('default:benchy', '3d_benchy.stl', [
            './models/3d_benchy.stl',
            'models/3d_benchy.stl',
            '../tests/fixtures/3d_benchy.stl',
            '/tests/fixtures/3d_benchy.stl',
          ]).then(function (rec) {
            buf = rec.ab;
            try { setMeshStats(parseStlMeshStats(rec.ab)); } catch (_) {}
            return { zb: parseStlZBounds(rec.ab), name: rec.name || 'benchy.stl', ab: rec.ab };
          });
        } else {
          chain = Promise.resolve({ zb: null, name: name });
          try { if (status.default_stl_info && status.default_stl_info.mesh) setMeshStats(status.default_stl_info.mesh); } catch (_) {}
        }
        return chain.then(function (info) {
          var gmEl = $('sel-gyroid-saddle');
          var gm = (gmEl && gmEl.value) ? gmEl.value : 'standard';
          if (useWasmSlicer) {
            var outName = String(info.name || 'slice.stl').replace(/\.(stl|3mf)$/i, '') + '.vir';
            return runWasmSliceWorker(info.ab || buf, gm, label, mySeq).then(function (res) {
              if (!res || res.__superseded) return { __superseded: true };
              return { __wasmResult: true, out_name: outName, ab: res.virBuffer, res: res };
            });
          }
          var q = '/api/slice/start?' + (file ? 'name=' + encodeURIComponent(info.name) : 'default=benchy')
            + (gm !== 'standard' ? '&gyroid_mode=' + encodeURIComponent(gm) : '');
          return fetch(q, { method: 'POST', body: buf || undefined }).then(function (r) {
            if (!r.ok) throw new Error('HTTP ' + r.status);
            return r.json();
          }).then(function (sj) {
            if (mySeq !== activeSliceSeq) {
              try { fetch('/api/slice/cancel?job=' + encodeURIComponent(sj.job), { method: 'POST' }).catch(function () {}); } catch (_) {}
              return { __superseded: true };
            }
            activeSliceJobId = sj.job;
            try { if (sj.mesh) setMeshStats(sj.mesh); } catch (_) {}
            return streamSliceProgress(sj.job, label).then(function (ev) { if (ev && ev.mesh) { try { setMeshStats(ev.mesh); } catch (_) {} } return sj; });
          });
        });
      });
    }).then(function (sj) {
      if (!sj || sj.__clientCacheHit || sj.__superseded || mySeq !== activeSliceSeq) return;
      activeSliceJobId = null;
      var abPromise = sj.__wasmResult
        ? Promise.resolve(sj.ab)
        : fetch('/api/slice/result?job=' + encodeURIComponent(sj.job)).then(function (r) {
            if (!r.ok) throw new Error('HTTP ' + r.status);
            return r.arrayBuffer();
          });
      return abPromise.then(function (ab) {
        if (cacheKey) {
          clientLruPut(cacheKey, { outName: (sj.out_name || 'slice.vir'), ab: ab });
          idbLruPut(cacheKey, (sj.out_name || 'slice.vir'), ab);
        }
        if (pendingPreserveView && pendingPreserveView.preserveView) {
          showLoading('Applying updated slice (' + gm0 + ')...');
        }
        loadBytesAsModel((sj.out_name || 'slice.vir'), ab);
        try { if (cacheKey && W && W.viz_cache_tag_slot) W.viz_cache_tag_slot(0, cacheKey); } catch (_) {}
        try { window.lastSliceVir = { name: (sj.out_name || 'slice.vir'), blob: new Blob([ab]) }; } catch (_) {}
        var sb = $('btn-save-vir');
        if (sb) sb.disabled = false;
        var dt = ((performance.now() - t0) / 1000).toFixed(2);
        recordSliceDuration(dt, sj.__wasmResult ? 'Tessera (WASM)' : 'Tessera');
        TelemetryLog('info', 'native sliced ' + label + ' in ' + dt + 's');
      });
    }).catch(function (err) {
      showError('Slice failed \u2014 tap for details', 'Slice failed: ' + err.message);
      TelemetryLog('error', 'native slice failed: ' + err.message);
    });
  }

  function recordSliceDuration(durationS, engineLabel) {
    // Ported from legacy main.js: stamp the slice duration across the HUD.
    var durVal = $('meta-slice-duration-val');
    if (durVal) durVal.textContent = durationS + 's (' + (engineLabel || 'Tessera') + ')';
    var durCont = $('meta-slice-duration-container');
    if (durCont) durCont.style.display = 'flex';
    setText('meta-slice-duration', durationS + ' s');
    setText('hud-slice-duration', durationS + ' s (' + (engineLabel || 'Tessera') + ')');
    var hudPill = $('hud-slice-duration-pill');
    if (hudPill) { hudPill.textContent = '(' + durationS + 's)'; hudPill.style.display = 'inline'; }
  }

  function sliceBenchmark(modelId, slicerEngine) {
    // Ported from legacy main.js sliceBenchmark, native-rendered: the
    // tessera path streams .vir and renders it live via loadBytesAsModel
    // (same as sliceAndLoad); gcode engines (prusa29/prusa30) have no tube
    // renderer in the native viewer, so the artifact stays downloadable and
    // the duration HUD still records the server wall-time.
    var modelSel = $('sel-benchmark-model');
    var modelText = (modelSel && modelSel.options && modelSel.selectedIndex >= 0)
      ? modelSel.options[modelSel.selectedIndex].text : modelId;
    var label = modelText + ' [' + slicerEngine + ']';
    var slicer = slicerEngine || 'tessera';
    var t0 = performance.now();
    showLoading('Slicing ' + label + '...');
    var gmEl = $('sel-gyroid-saddle');
    var gm = (gmEl && gmEl.value) ? gmEl.value : 'standard';
    if (sliceBackendMode === 'wasm') {
      if (slicer !== 'tessera') {
        showError('Static mode supports Tessera WASM only', 'External CLI slicers (' + slicer + ') require tools/serve.py');
        return;
      }
      var stlFile = String(modelId || '3d_benchy').replace(/\.stl$/i, '') + '.stl';
      var mySeq = ++activeSliceSeq;
      var bKey = 'wasm-' + (staticBuildTag || 'v1') + '|bench:' + stlFile + '|' + gm;
      var cached = clientLruGet(bKey);
      if (cached && cached.ab) {
        loadBytesAsModel(cached.outName, cached.ab);
        recordSliceDuration(((performance.now() - t0) / 1000).toFixed(2), 'Tessera (cached)');
        return;
      }
      idbLruGet(bKey).then(function (idbHit) {
        if (idbHit && idbHit.ab) {
          clientLruPut(bKey, idbHit);
          loadBytesAsModel(idbHit.outName, idbHit.ab);
          recordSliceDuration(((performance.now() - t0) / 1000).toFixed(2), 'Tessera (local cache)');
          return;
        }
        return fetchBundledStl('bench:' + stlFile, stlFile, [
          './models/' + stlFile,
          'models/' + stlFile,
          '../tests/fixtures/benchmark_models/' + stlFile,
          '/tests/fixtures/benchmark_models/' + stlFile,
          '../tests/fixtures/' + stlFile,
          '/tests/fixtures/' + stlFile,
        ]).then(function (rec) {
          try { setMeshStats(parseStlMeshStats(rec.ab)); } catch (_) {}
          return runWasmSliceWorker(rec.ab, gm, label, mySeq).then(function (res) {
            if (!res || res.__superseded) return;
            var outName = stlFile.replace(/\.stl$/i, '') + '.vir';
            clientLruPut(bKey, { outName: outName, ab: res.virBuffer });
            idbLruPut(bKey, outName, res.virBuffer);
            loadBytesAsModel(outName, res.virBuffer);
            try { window.lastSliceVir = { name: outName, blob: new Blob([res.virBuffer]) }; } catch (_) {}
            var sb = $('btn-save-vir');
            if (sb) sb.disabled = false;
            recordSliceDuration(((performance.now() - t0) / 1000).toFixed(2), 'Tessera (WASM)');
          });
        });
      }).catch(function (err) {
        showError('Slice failed \u2014 tap for details', 'WASM benchmark slice failed: ' + err.message);
      });
      return;
    }
    fetch('/api/slice/start?model=' + encodeURIComponent(modelId) + '&slicer=' + encodeURIComponent(slicer)
      + (gm !== 'standard' ? '&gyroid_mode=' + encodeURIComponent(gm) : ''), { method: 'POST' })
      .then(function (r) {
        if (!r.ok) throw new Error('HTTP ' + r.status);
        return r.json();
      })
      .then(function (sj) { try { if (sj.mesh) setMeshStats(sj.mesh); } catch (_) {} return streamSliceProgress(sj.job, label).then(function (ev) { if (ev && ev.mesh) { try { setMeshStats(ev.mesh); } catch (_) {} } return sj; }); })
      .then(function (sj) {
        return fetch('/api/slice/result?job=' + encodeURIComponent(sj.job)).then(function (r) {
          if (!r.ok) throw new Error('HTTP ' + r.status);
          return r.arrayBuffer();
        }).then(function (ab) { return { sj: sj, ab: ab }; });
      })
      .then(function (t) {
        var outName = t.sj.out_name || 'slice.vir';
        try { window.lastSliceVir = { name: outName, blob: new Blob([t.ab]) }; } catch (_) {}
        var sb = $('btn-save-vir');
        if (sb) { sb.disabled = false; sb.title = 'Download ' + outName; }
        var dt = ((performance.now() - t0) / 1000).toFixed(2);
        if (slicer === 'tessera') {
          loadBytesAsModel(outName, t.ab);
          recordSliceDuration(dt, 'Tessera Slicer');
          TelemetryLog('info', 'Sliced benchmark ' + label + ' -> ' + outName + ' (tessera vir, live rendered)');
        } else {
          var engineLabel = slicer === 'prusa30' ? 'PrusaSlicer 3.0' : 'PrusaSlicer 2.9';
          recordSliceDuration(dt, engineLabel);
          setText('hud-file-name', outName + ' (gcode: download only, no native preview)');
          TelemetryLog('info', 'Sliced benchmark ' + label + ' -> ' + outName + ' (gcode, download only)');
        }
      })
      .catch(function (err) {
        showError('Slice failed \u2014 tap for details', 'Slice failed: ' + err.message);
        TelemetryLog('error', 'benchmark slice failed: ' + err.message);
      });
  }

  function initBenchmarkSuite() {
    // Ported verbatim from legacy main.js: populate the model/engine
    // selects from the server catalog (pure fetch + DOM, no renderer).
    if (isStaticPagesHost() || window.__staticClientMode) return;
    fetch('/api/slice/models').then(function (res) {
      if (!res.ok) return;
      return res.json();
    }).then(function (data) {
      if (!data) return;
      if (data.models && Array.isArray(data.models) && data.models.length > 0) {
        var sel = $('sel-benchmark-model');
        if (sel) {
          var curVal = sel.value;
          sel.innerHTML = '';
          data.models.forEach(function (m) {
            var opt = document.createElement('option');
            opt.value = m.id; opt.textContent = m.name; opt.title = m.description || '';
            sel.appendChild(opt);
          });
          if (curVal) sel.value = curVal;
        }
      }
      if (data.slicers && Array.isArray(data.slicers) && data.slicers.length > 0) {
        var sel2 = $('sel-slicer-engine');
        if (sel2) {
          var cur2 = sel2.value;
          sel2.innerHTML = '';
          data.slicers.forEach(function (s) {
            var opt = document.createElement('option');
            opt.value = s.id; opt.textContent = s.name; opt.title = s.description || '';
            sel2.appendChild(opt);
          });
          if (cur2) sel2.value = cur2;
        }
      }
    }).catch(function () {});
  }

  function runSlicerBenchmark() {
    // Ported verbatim from legacy main.js: POST /api/slice/benchmark and
    // render the 3-engine speed table (pure DOM, no renderer dependency).
    var modelSel = $('sel-benchmark-model');
    var modelId = modelSel ? modelSel.value : 'calibration_cube';
    var btn = $('btn-benchmark-all-slicers');
    var resCont = $('benchmark-results-container');
    var tbody = $('benchmark-results-tbody');
    var tag = $('benchmark-model-tag');
    var note = $('benchmark-summary-note');
    if (btn) { btn.disabled = true; btn.textContent = '\u23f1\ufe0f Benchmarking 3 engines...'; }
    if (resCont) resCont.style.display = 'block';
    if (tbody) tbody.innerHTML = '<tr><td colspan="4" style="padding:10px; text-align:center; color:#89b4fa;">Running Tessera Slicer, PrusaSlicer 2.9, and PrusaSlicer 3.0...</td></tr>';
    if (tag) tag.textContent = modelId;
    if (isStaticPagesHost() || window.__staticClientMode) {
      if (btn) { btn.disabled = false; btn.textContent = 'Benchmark all slicers'; }
      if (note) note.textContent = 'Multi-engine benchmark requires local tools/serve.py (PrusaSlicer is not available in static GitHub Pages mode).';
      if (tbody) tbody.innerHTML = '<tr><td colspan="4" style="padding:10px; text-align:center; color:#cdd6f4;">Unavailable in static GitHub Pages mode &mdash; run locally with <b>python3 tools/serve.py</b>.</td></tr>';
      return;
    }
    if (note) note.textContent = 'Measuring server-side execution wall-time with high-resolution timers...';
    fetch('/api/slice/benchmark?model=' + encodeURIComponent(modelId), { method: 'POST' })
      .then(function (res) {
        if (!res.ok) {
          return res.json().catch(function () { return {}; }).then(function (j) {
            throw new Error(j.error || ('HTTP ' + res.status));
          });
        }
        return res.json();
      })
      .then(function (data) {
        if (tag) tag.textContent = data.model_name || data.model_file || modelId;
        if (!tbody) return;
        tbody.innerHTML = '';
        data.results.forEach(function (r) {
          var tr = document.createElement('tr');
          tr.style.borderBottom = '1px solid #313244';
          var isTessera = r.slicer === 'tessera';
          if (isTessera) tr.style.background = 'rgba(80, 250, 123, 0.08)';
          var nameTd = document.createElement('td');
          nameTd.style.padding = '6px';
          nameTd.innerHTML = '<strong>' + r.name + '</strong><br><span style="color:var(--text-muted); font-size:0.65rem;">' + r.format.toUpperCase() + '</span>';
          tr.appendChild(nameTd);
          var timeTd = document.createElement('td');
          timeTd.style.padding = '6px'; timeTd.style.textAlign = 'right';
          timeTd.style.fontFamily = 'monospace'; timeTd.style.fontWeight = '600';
          timeTd.style.color = isTessera ? '#50fa7b' : '#cdd6f4';
          timeTd.textContent = r.time_s !== null ? (r.time_s.toFixed(3) + ' s') : 'Error';
          tr.appendChild(timeTd);
          var speedTd = document.createElement('td');
          speedTd.style.padding = '6px'; speedTd.style.textAlign = 'right'; speedTd.style.fontWeight = '700';
          if (r.speedup !== null) {
            speedTd.style.color = (r.speedup >= 1.0) ? (isTessera ? '#50fa7b' : '#89b4fa') : '#f38ba8';
            speedTd.textContent = r.speedup.toFixed(2) + 'x';
          } else speedTd.textContent = '-';
          tr.appendChild(speedTd);
          var sizeTd = document.createElement('td');
          sizeTd.style.padding = '6px'; sizeTd.style.textAlign = 'right';
          sizeTd.style.fontFamily = 'monospace'; sizeTd.style.color = 'var(--text-muted)';
          sizeTd.textContent = (r.size_bytes / 1024).toFixed(1) + ' KB';
          tr.appendChild(sizeTd);
          tbody.appendChild(tr);
        });
        if (note) {
          var tesseraRes = null, prusaRes = null;
          data.results.forEach(function (r) {
            if (r.slicer === 'tessera') tesseraRes = r;
            if (r.slicer === 'prusa29') prusaRes = r;
          });
          if (tesseraRes && prusaRes && tesseraRes.time_s && prusaRes.time_s) {
            var speedup = (prusaRes.time_s / tesseraRes.time_s).toFixed(2);
            note.innerHTML = '\ud83d\ude80 <strong style="color:#50fa7b;">Tessera Slicer is ' + speedup + 'x faster</strong> than PrusaSlicer 2.9 on ' + data.model_name + ' (' + tesseraRes.time_s.toFixed(2) + 's vs ' + prusaRes.time_s.toFixed(2) + 's) with live per-layer spline streaming.';
          }
        }
      })
      .catch(function (err) {
        if (tbody) tbody.innerHTML = '<tr><td colspan="4" style="padding:10px; text-align:center; color:#f38ba8;">Benchmark failed: ' + err.message + '</td></tr>';
      })
      .then(function () {
        if (btn) { btn.disabled = false; btn.textContent = '\u23f1\ufe0f Benchmark Slicing Speed (All 3 Slicers)'; }
      });
  }

  function wireSlice() {
    var lastSliceSource = { kind: 'benchy', file: null, modelId: '3d_benchy' };
    var fs = $('file-stl');
    if (fs) fs.addEventListener('change', function (e) {
      var f = e.target.files && e.target.files[0];
      e.target.value = '';
      if (f) {
        lastSliceSource = { kind: 'file', file: f, modelId: null };
        sliceAndLoad(f);
      }
    });
    var bb = $('btn-slice-benchy');
    if (bb) bb.addEventListener('click', function () {
      lastSliceSource = { kind: 'benchy', file: null, modelId: '3d_benchy' };
      sliceAndLoad(null);
    });
    var gms = $('sel-gyroid-saddle');
    if (gms && !gms.__nativeWired) {
      gms.__nativeWired = true;
      gms.addEventListener('change', function () {
        pendingPreserveView = { preserveView: true, layer: curLayer, layerMin: curLayerMin, intra1000: curIntra1000 };
        if (lastSliceSource.kind === 'file' && lastSliceSource.file) {
          sliceAndLoad(lastSliceSource.file);
        } else if (lastSliceSource.kind === 'benchmark' && lastSliceSource.modelId) {
          sliceBenchmark(lastSliceSource.modelId, 'tessera');
        } else {
          sliceAndLoad(null);
        }
      });
    }
    var sv = $('btn-save-vir');
    if (sv) sv.addEventListener('click', function () {
      try {
        if (!window.lastSliceVir) return;
        var a = document.createElement('a');
        a.href = URL.createObjectURL(window.lastSliceVir.blob);
        a.download = window.lastSliceVir.name;
        a.click();
        setTimeout(function () { URL.revokeObjectURL(a.href); }, 5000);
      } catch (_) {}
    });
    var bbm = $('btn-slice-benchmark');
    if (bbm && !bbm.__nativeWired) {
      bbm.__nativeWired = true;
      bbm.addEventListener('click', function () {
        var modelSel = $('sel-benchmark-model');
        var slicerSel = $('sel-slicer-engine');
        var mid = modelSel ? modelSel.value : '3d_benchy';
        lastSliceSource = { kind: 'benchmark', file: null, modelId: mid };
        sliceBenchmark(mid, slicerSel ? slicerSel.value : 'tessera');
      });
    }
    var bba = $('btn-benchmark-all-slicers');
    if (bba && !bba.__nativeWired) {
      bba.__nativeWired = true;
      bba.addEventListener('click', runSlicerBenchmark);
    }
  }

  function syncViewportSize() {
    var s = sizeCanvas();
    sendViewportSize(s);
  }

  function sendViewportSize(s) {
    if (!W || !ready) return;
    // CLAIM-1019: dedup lives here (single owner) and lastSentW/H
    // advance ONLY on success. A viz_resize throw used to be swallowed
    // AFTER the stamp, so the new box read "already sent" on every
    // later path (converge, RO, late timer) and the WASM surface stayed
    // at the old size with the mode button showing the new mode — the
    // reported full->split wedge. Now the stamp follows success and the
    // failure is telemetered, so the next poll retries the live box.
    if (s.w === lastSentW && s.h === lastSentH) return;
    try {
      W.viz_resize(s.w, s.h);
      lastSentW = s.w; lastSentH = s.h;
      recordFrame();
    } catch (err) {
      try { TelemetryLog('error', 'viz_resize failed: ' + ((err && err.message) || err)); } catch (_) {}
    }
  }

  // CLAIM-1009: converge the WASM surface by polling the live box until it
  // stops changing. The old fixed samples (now / rAF / +320ms) can ALL land
  // mid-transition when the browser restarts or defers layout (leaving the
  // fixed-position vp-full overlay re-runs flex layout plus the height
  // transition), stranding the canvas at a stale size with no later event to
  // repair it — exactly the reported full->split no-resize. Polling until
  // stable converges no matter when the box settles; rapid re-clicks restart
  // the poll via the timer guard.
  var vpConvergeTimer = 0;
  var vpLateTimer = 0;
  function convergeViewportSize() {
    if (vpConvergeTimer) { try { clearTimeout(vpConvergeTimer); } catch (_) {} vpConvergeTimer = 0; }
    try { void container.offsetWidth; } catch (_) {} // post-class reflow: first read is never pre-change
    lastSentW = 0; lastSentH = 0; // RO-dedup must not shadow the new box
    var lastW = -1, lastH = -1, stable = 0, guard = 0;
    var step = function () {
      var s = sizeCanvas();
      if (s.w !== lastW || s.h !== lastH) { lastW = s.w; lastH = s.h; stable = 0; }
      else { stable += 1; }
      // CLAIM-1013: send ONLY on change (same dedup contract as the RO path).
      // The old repaint-every-step reconfigured the wgpu surface up to 15x
      // per transition; on phones that storm wedged full->split at a stale
      // size, and sizeCanvas no longer clears the buffer when unchanged, so
      // unchanged steps owe no repaint. The rAF tick repaints anyway.
      // (CLAIM-1019: sendViewportSize dedups + stamps on success itself.)
      sendViewportSize(s);
      guard += 1;
      if (stable < 2 && guard < 15) { vpConvergeTimer = setTimeout(step, 80); }
      else { vpConvergeTimer = 0; }
    };
    step();
  }

  function setViewportMode(id) {
    var modes = { 'btn-vp-min': 'vp-min', 'btn-vp-normal': '', 'btn-vp-full': 'vp-full' };
    if (!container) return;
    // CLAIM-1112: Full/Min->Normal used to freeze at the old box on Android
    // Chrome (fixed-overlay/camped-min box + restored height transition +
    // position flip in one style change), then at full height via a
    // canvas-intrinsic-size flex feedback loop. Both are fixed at the source
    // (no height transitions in CSS; canvas is out-of-flow absolute), and
    // this suppression stays as belt-and-braces for older cached
    // stylesheets: leave a mode with transition:none + forced reflow, swap
    // classes, commit the final box synchronously, restore the author
    // transition value two frames later.
    var leavingMode = false;
    try { leavingMode = container.classList.contains('vp-min') || container.classList.contains('vp-full'); } catch (_) {}
    var prevTransition = '';
    if (leavingMode) {
      try {
        prevTransition = container.style.transition;
        container.style.transition = 'none';
        void container.offsetHeight; // commit suppression before the swap
      } catch (_) {}
    }
    container.classList.remove('vp-min', 'vp-full');
    if (modes[id]) container.classList.add(modes[id]);
    try { void container.offsetHeight; } catch (_) {} // commit final box now
    if (leavingMode) {
      var restoreTrans = function () {
        try {
          if (prevTransition) container.style.transition = prevTransition;
          else if (container.style.removeProperty) container.style.removeProperty('transition');
          else container.style.transition = '';
        } catch (_) {}
      };
      setTimeout(restoreTrans, 32);
    }
    ['btn-vp-min', 'btn-vp-normal', 'btn-vp-full'].forEach(function (o) {
      var ob = $(o);
      if (ob) ob.classList.toggle('active', o === id);
    });
    // CLAIM-1005: lock body scroll while the fixed overlay owns the screen
    // (phone URL-bar show/hide resizes dvh mid-gesture and used to strand the
    // canvas at a stale height); always release on the way back to split view.
    try {
      document.body.classList.toggle('vp-full-open', id === 'btn-vp-full');
    } catch (_) {}
    // CLAIM-1005/1112: mode switches snap (no height transitions in CSS, so
    // there is no mid-transition box). Sync now, on the next frame, at any
    // transition end (older cached stylesheets), and once more past the
    // phone URL-bar settle so the final box always wins. The
    // ResizeObserver in wireResize() also converges these independently.
    syncViewportSize();
    setTimeout(syncViewportSize, 16);
    convergeViewportSize();
    // CLAIM-1013: one guaranteed late sync past the transition AND past the
    // phone URL-bar settle (~300ms+). Routed through the deduped RO path so
    // a settled layout is a no-op; rescues the box if the converge guard
    // exhausted mid-wobble or an RO delivery was dropped (RO-loop skip).
    if (vpLateTimer) { try { clearTimeout(vpLateTimer); } catch (_) {} vpLateTimer = 0; }
    vpLateTimer = setTimeout(function () {
      vpLateTimer = 0;
      try {
        // CLAIM-1019: sendViewportSize dedups + stamps on success itself;
        // a failed viz_resize stays unstamped so a later path retries.
        var s = sizeCanvas();
        sendViewportSize(s);
      } catch (_) {}
    }, 1200);
  }

  // HUD job badge: the header pill (target + file + slice time + chevron)
  // toggles #hud-overlay.collapsed to show/hide the details dropdown.
  // The only handler used to live in the unloaded legacy main.js, so the
  // pill rendered with a click affordance (cursor + title + chevron) that
  // did nothing. Native owns it now, same pattern as wireViewportTabs.
  function wireHudToggle() {
    var header = $('hud-header');
    if (header && !header.__nativeWired) {
      header.__nativeWired = true;
      header.addEventListener('click', function (e) {
        try {
          if (e && e.stopPropagation) e.stopPropagation();
          var hud = $('hud-overlay');
          if (hud) hud.classList.toggle('collapsed');
        } catch (_) {}
      });
    }
    // Clicking anywhere outside the open dropdown collapses it again.
    if (!document.__hudOutsideWired) {
      document.__hudOutsideWired = true;
      document.addEventListener('click', function (e) {
        try {
          var hud = $('hud-overlay');
          if (hud && !hud.classList.contains('collapsed') && e && e.target && !hud.contains(e.target)) {
            hud.classList.add('collapsed');
          }
        } catch (_) {}
      });
    }
  }

  // CLAIM-1010: one-click frame snapshot into the /shots/ review server.
  // Page JS cannot screenshot the full browser chrome/DOM silently:
  // getDisplayMedia needs a permission prompt on every call and DOM
  // rasterizers cannot read the WebGPU canvas. So this captures the 3D
  // surface only: render synchronously, then toBlob in the SAME task (the
  // drawing buffer is only guaranteed valid until the task yields), then
  // multipart POST field 'shot' to /shots/upload asking for JSON, and open
  // the saved frame in /shots/view for pin/rect annotation.
  // CLAIM-1011: snapshot feedback toast. The first hook failed silently:
  // wasm-not-ready, blank capture, and a missing serve.py API only reached
  // TelemetryLog, so a click could look "broken". Every state now also
  // paints an on-screen toast: capturing -> uploading -> saved (frame name
  // + View/annotate link + gallery link) or error (reason + remedy hint).
  // Click dismisses; success auto-dismisses after 9s.
  var shotToast = null;
  function shotToastEl() {
    if (shotToast && shotToast.parentNode) return shotToast;
    // Prefer the static placeholder in index.html (dom_refs gate); the
    // dynamic build below is the fallback for stale cached markup.
    var d = null;
    try { d = document.getElementById('shot-toast'); } catch (_) {}
    if (!d) {
      d = document.createElement('div');
      d.id = 'shot-toast';
      d.setAttribute('role', 'status');
      document.body.appendChild(d);
    } else if (d.parentNode && d.parentNode !== document.body && document.body) {
      // Never leave the toast inside #viewport-topbar (pointer-events:none + flex row).
      document.body.appendChild(d);
    }
    if (!d.__styled) {
      d.__styled = true;
      d.style.position = 'fixed';
      d.style.left = '50%';
      d.style.bottom = '18px';
      d.style.transform = 'translateX(-50%)';
      d.style.zIndex = '10050';
      d.style.pointerEvents = 'auto';
    }
    shotToast = d;
    return d;
  }
  function hideShotToast() {
    try {
      var d = shotToastEl();
      if (d.__timer) { clearTimeout(d.__timer); d.__timer = null; }
      d.style.display = 'none';
    } catch (_) {}
  }
  function shotSay(html, sticky) {
    try {
      var d = shotToastEl();
      d.innerHTML = '<button type="button" data-shot-close aria-label="Close">&times;</button>' + html;
      var x = d.querySelector('[data-shot-close]');
      if (x) {
        x.addEventListener('click', function (ev) {
          if (ev && ev.stopPropagation) ev.stopPropagation();
          hideShotToast();
        });
      }
      d.style.display = 'block';
      if (d.__timer) clearTimeout(d.__timer);
      if (!sticky) d.__timer = setTimeout(hideShotToast, 9000);
      var plain = String(html).replace(/<[^>]+>/g, ' ').replace(/&[a-z]+;/gi, ' ').replace(/\s+/g, ' ').trim();
      if (plain) recordAction(plain);
    } catch (_) {}
  }
  function shotEsc(s) {
    return String(s).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
  }
  // CLAIM-1017: one-tap copy of the saved frame name/id. Clipboard API
  // needs a secure context (same caveat as the error-overlay Copy), so a
  // textarea+execCommand fallback is baked in; failure keeps the name
  // on screen with a long-press hint instead of failing silently.
  function copyText(t, btn) {
    function done() {
      if (btn) {
        var orig = btn.getAttribute('data-orig-label') || btn.textContent || 'Copy id';
        btn.setAttribute('data-orig-label', orig);
        btn.textContent = 'Copied';
        if (btn.__copyTimer) clearTimeout(btn.__copyTimer);
        btn.__copyTimer = setTimeout(function () {
          btn.textContent = orig;
          btn.__copyTimer = null;
        }, 1800);
        return;
      }
      shotSay('Copied: <b>' + shotEsc(t) + '</b>');
    }
    function fallback() {
      try {
        var ta = document.createElement('textarea');
        ta.value = String(t);
        ta.style.cssText = 'position:fixed;opacity:0;';
        document.body.appendChild(ta);
        ta.select();
        document.execCommand('copy');
        ta.parentNode.removeChild(ta);
        done();
      } catch (e) {
        TelemetryLog('error', 'copy: ' + e);
        if (btn) {
          btn.textContent = 'Copy failed';
          return;
        }
        shotSay('Copy failed &mdash; long-press the name to copy it.', true);
      }
    }
    try {
      if (navigator.clipboard && navigator.clipboard.writeText) {
        navigator.clipboard.writeText(String(t)).then(done, fallback);
        return;
      }
    } catch (_) {}
    fallback();
  }
  // CLAIM-1015: full-page snapshot (DOM + 3D surface composited). Page JS
  // cannot screenshot browser chrome silently (getDisplayMedia prompts),
  // and SVG foreignObject cannot raster the WebGPU canvas — so serialize
  // the DOM (inline <style> travels with it; no external assets on this
  // page), raster it, then drawImage the live canvas over its DOM rect.
  // Canvas-only capture stays as the fallback on any failure.
  function pageComposite(cb) {
    try {
      var toast = $('shot-toast');
      var toastDisp = toast ? toast.style.display : null;
      if (toast) toast.style.display = 'none';
      function restore() { if (toast && toastDisp !== null) toast.style.display = toastDisp; }
      var doc = document.documentElement;
      var W = Math.max(doc.scrollWidth, window.innerWidth || 0);
      var H = Math.max(doc.scrollHeight, window.innerHeight || 0);
      if (!W || !H || W > 6000 || H > 12000) { restore(); cb(null); return; }
      // Carry live input values into the clone (attributes render; the
      // .value property does not serialize).
      var live = doc.querySelectorAll('input[type=text], textarea');
      var clone = doc.cloneNode(true);
      // CLAIM-1028: hide the live canvas inside the serialization clone so the
      // DOM raster has a transparent hole where the 3D surface sits (overlays
      // above it still rasterize). visibility:hidden preserves layout.
      // CLAIM-1030: the canvas fills #viewport-container 100%, but the
      // container itself paints opaque #090b10 — without clearing it the DOM
      // raster buries the 3D bitmap under a near-black rect (the "black 3D
      // area" in snapshots). Inline transparent wins over the stylesheet,
      // and affects only the canvas-covered rect, so overlays still draw.
      try { var cc = clone.querySelector('#webgl-canvas'); if (cc) cc.style.visibility = 'hidden'; } catch (_) {}
      try { var vc = clone.querySelector('#viewport-container'); if (vc) vc.style.setProperty('background', 'transparent', 'important'); } catch (_) {}
      // CLAIM-1117: CLAIM-1030 cleared #viewport-container but the DOM
      // raster still paints the BODY background (#0c0e14) across the whole
      // page — including over the 3D rect, reburying the bitmap the
      // transparent container exposed. Clear every ancestor that paints
      // behind the canvas (html/body/app shell); the sidebar keeps its own
      // opaque card background so UI chrome still rasterizes.
      try { clone.style.setProperty('background', 'transparent', 'important'); } catch (_) {}
      try { var cbody = clone.querySelector('body'); if (cbody) cbody.style.setProperty('background', 'transparent', 'important'); } catch (_) {}
      try { var capc = clone.querySelector('#app-container'); if (capc) capc.style.setProperty('background', 'transparent', 'important'); } catch (_) {}
      var cfields = clone.querySelectorAll('input[type=text], textarea');
      for (var k = 0; k < live.length && k < cfields.length; k++) {
        cfields[k].setAttribute('value', live[k].value);
        if (cfields[k].tagName === 'TEXTAREA') cfields[k].textContent = live[k].value;
      }
      // Preserve live checkbox/radio checked state in the serialized clone.
      var liveChk = doc.querySelectorAll('input[type=checkbox], input[type=radio]');
      var cloneChk = clone.querySelectorAll('input[type=checkbox], input[type=radio]');
      for (var ci = 0; ci < liveChk.length && ci < cloneChk.length; ci++) {
        if (liveChk[ci].checked) cloneChk[ci].setAttribute('checked', 'checked');
        else cloneChk[ci].removeAttribute('checked');
      }
      // Preserve scrollTop/scrollLeft of scrolled inner containers (e.g. .content)
      // and document.body/window scroll (mobile portrait where body scrolls under
      // sticky #viewport-container) because SVG foreignObject resets scroll to 0.
      var bodySy = (document.body ? document.body.scrollTop : 0) || (window.scrollY || window.pageYOffset || 0);
      try {
        if (bodySy > 0) {
          var cside = clone.querySelector('#sidebar');
          var cvc = clone.querySelector('#viewport-container');
          if (cside) {
            cside.style.clipPath = 'inset(' + bodySy + 'px 0 0 0)';
            cside.style.transform = 'translateY(' + (-bodySy) + 'px)';
          }
          if (cvc) {
            cvc.style.position = 'relative';
            cvc.style.zIndex = '20';
          }
        }
        var liveAll = doc.querySelectorAll('*');
        var cloneAll = clone.querySelectorAll('*');
        // Read pass: collect live scroll/layout metrics before mutating the clone
        var scrollSnap = [];
        for (var si = 0; si < liveAll.length && si < cloneAll.length; si++) {
          var lel = liveAll[si];
          var st = lel.scrollTop || 0;
          var sl = lel.scrollLeft || 0;
          if ((st > 0 || sl > 0) && lel !== doc && lel !== document.body) {
            var cs = window.getComputedStyle(lel);
            scrollSnap.push({
              cel: cloneAll[si],
              st: st,
              sl: sl,
              ch: lel.clientHeight || 0,
              display: cs.display || 'block',
              flexDirection: cs.flexDirection || '',
              gap: cs.gap || ''
            });
          }
        }
        // Write pass: mutate detached clone nodes only (zero interleaved live reflow)
        for (var wi = 0; wi < scrollSnap.length; wi++) {
          var srec = scrollSnap[wi];
          var cel = srec.cel;
          if (srec.ch > 0) cel.style.height = srec.ch + 'px';
          cel.style.overflow = 'hidden';
          var wrap = document.createElement('div');
          wrap.style.display = srec.display;
          if (srec.flexDirection) wrap.style.flexDirection = srec.flexDirection;
          if (srec.gap) wrap.style.gap = srec.gap;
          wrap.style.transform = 'translate(' + (-srec.sl) + 'px, ' + (-srec.st) + 'px)';
          while (cel.firstChild) wrap.appendChild(cel.firstChild);
          cel.appendChild(wrap);
        }
      } catch (_) {}
      var svg = '<svg xmlns="http://www.w3.org/2000/svg" width="' + W + '" height="' + H + '">' +
        '<foreignObject width="100%" height="100%">' +
        new XMLSerializer().serializeToString(clone) +
        '</foreignObject></svg>';
      var img = new Image();
      img.onload = function () {
        try {
          var dpr = Math.min(window.devicePixelRatio || 1, 2);
          var c = document.createElement('canvas');
          c.width = Math.round(W * dpr);
          c.height = Math.round(H * dpr);
          var g = c.getContext('2d');
          if (!g) { restore(); cb(null); return; }
          // CLAIM-1117: the clone is transparent wherever the page
          // background showed, so pre-fill the live page color first —
          // margins match and only the 3D rect stays a true hole.
          var pageBgFill = '#0c0e14';
          try { pageBgFill = window.getComputedStyle(document.body).backgroundColor || pageBgFill; } catch (_) {}
          try { g.fillStyle = pageBgFill; g.fillRect(0, 0, c.width, c.height); } catch (_) {}
          g.scale(dpr, dpr);
          // CLAIM-1028: paint the 3D bitmap FIRST, then the DOM raster (which
          // carries the HUD/topbar overlays) over it. Previous order buried
          // overlays inside the canvas rect under the opaque canvas bitmap.
          // CLAIM-1025: the WebGPU drawing buffer is only valid until the
          // compositing task yields, and img.onload runs tasks after the
          // click-task renderNow — so a same-task re-render here is what
          // keeps drawImage(canvas) from reading back a black surface.
          try { if (perfState.tier > 0) restoreFullQuality(false); renderNow(); } catch (_) {}
          var r = canvas.getBoundingClientRect();
          var sx = bodySy > 0 ? 0 : (window.scrollX || window.pageXOffset || 0);
          var sy = bodySy > 0 ? 0 : (window.scrollY || window.pageYOffset || 0);
          try { g.drawImage(canvas, r.left + sx, r.top + sy, r.width, r.height); } catch (_) {}
          g.drawImage(img, 0, 0, W, H);
          restore();
          if (typeof c.toBlob !== 'function') { cb(null); return; }
          c.toBlob(function (b) { cb(b); }, 'image/png');
        } catch (e) { restore(); cb(null); }
      };
      img.onerror = function () { restore(); cb(null); };
      img.src = 'data:image/svg+xml;charset=utf-8,' + encodeURIComponent(svg);
    } catch (_) { cb(null); }
  }
  function isStaticPagesHost() {
    try {
      var h = String((window.location && window.location.hostname) || '');
      var proto = String((window.location && window.location.protocol) || '');
      return /(^|\.)github\.io$/i.test(h) || proto === 'file:';
    } catch (_) { return false; }
  }
  function wireSnapshot() {
    var g = $('btn-shot-gallery');
    if (g && !g.__localGalleryWired) {
      g.__localGalleryWired = true;
      g.addEventListener('click', function (ev) {
        if (!window.__shotsLocal || typeof window.__shotsLocal.openGallery !== 'function') return;
        if (ev && (ev.metaKey || ev.ctrlKey || ev.shiftKey || ev.button === 1)) return;
        if (isStaticPagesHost() || typeof fetch !== 'function') {
          ev.preventDefault();
          if (ev.stopImmediatePropagation) ev.stopImmediatePropagation();
          window.__shotsLocal.openGallery();
          return;
        }
        ev.preventDefault();
        fetch('/api/shots', { method: 'GET', headers: { 'Accept': 'application/json' } }).then(function (r) {
          if (r && r.ok) { window.location.href = '/shots/'; return; }
          window.__shotsLocal.openGallery();
        }).catch(function () {
          window.__shotsLocal.openGallery();
        });
      }, true);
    }
    var b = $('btn-shot-snapshot');
    if (!b || b.__nativeWired) return;
    b.__nativeWired = true;
    b.addEventListener('click', function () {
      try {
        if (b.__shotBusy) return;
        if (!W || !ready) {
          TelemetryLog('warn', 'snapshot: wasm not ready');
          shotSay('Snapshot unavailable: the 3D engine is not ready yet. Wait for the model to load, then retry.', true);
          return;
        }
        if (!canvas) {
          TelemetryLog('warn', 'snapshot: no canvas');
          shotSay('Snapshot unavailable: preview canvas not found. Reload the viewer and retry.', true);
          return;
        }
        b.__shotBusy = true;
        b.disabled = true;
        shotSay('Capturing frame&hellip;');
        renderNow();
        function shotDone() { b.__shotBusy = false; b.disabled = false; }
        if (typeof canvas.toBlob !== 'function') {
          TelemetryLog('error', 'snapshot: toBlob unavailable');
          shotSay('Snapshot failed: this browser cannot capture the canvas (toBlob missing).', true);
          shotDone();
          return;
        }
        var stamp = new Date().toISOString().replace(/[:.]/g, '-');
        function doUpload(blob, suffix) {
          try {
            if (!blob) {
              TelemetryLog('error', 'snapshot: blank capture (buffer already composited?)');
              shotSay('Snapshot failed: the frame came back blank. Retry once the preview has rendered.', true);
              shotDone();
              return;
            }
            function saveLocalAndToast() {
              if (!window.__shotsLocal || typeof window.__shotsLocal.saveShot !== 'function') return false;
              var fname = 'viewer-snapshot-' + stamp + suffix + '.png';
              window.__shotsLocal.saveShot(blob, fname).then(function (rec) {
                shotDone();
                shotSay('<div class="shot-toast-title">Snapshot saved locally</div>' +
                  '<div class="shot-toast-sub" title="' + shotEsc(rec.id) + '">' + shotEsc(rec.id) + '</div>' +
                  '<div class="shot-toast-actions">' +
                  '<button type="button" data-local-view>Markup</button>' +
                  '<button type="button" data-local-gallery>Gallery</button>' +
                  '<button type="button" data-local-html>HTML</button>' +
                  '<button type="button" data-local-copy>Copy prompt</button>' +
                  '<button type="button" data-local-md>prompt.md</button>' +
                  '</div>', true);
                var te = shotToastEl();
                var bindL = function (sel, fn) {
                  var el = te.querySelector(sel);
                  if (el && !el.__wired) {
                    el.__wired = true;
                    el.addEventListener('click', function (ev) {
                      if (ev && ev.stopPropagation) ev.stopPropagation();
                      fn(el);
                    });
                  }
                };
                bindL('[data-local-view]', function () { window.__shotsLocal.openViewer(rec.id); });
                bindL('[data-local-gallery]', function () { window.__shotsLocal.openGallery(); });
                bindL('[data-local-html]', function () { window.__shotsLocal.downloadHtml(rec.id); });
                bindL('[data-local-copy]', function (el) { window.__shotsLocal.copyPrompt(rec.id, el); });
                bindL('[data-local-md]', function () { window.__shotsLocal.downloadPrompt(rec.id); });
              }).catch(function (le) {
                shotDone();
                var lmsg = String((le && le.message) || le);
                TelemetryLog('error', 'snapshot local save: ' + lmsg);
                shotSay('Snapshot save failed (' + shotEsc(lmsg) + ').', true);
              });
              return true;
            }
            if (isStaticPagesHost() && saveLocalAndToast()) return;
            shotSay('Uploading snapshot&hellip;');
            var fd = new FormData();
            fd.append('shot', blob, 'viewer-snapshot-' + stamp + suffix + '.png');
            fetch('/shots/upload', {
              method: 'POST',
              body: fd,
              headers: { 'Accept': 'application/json' }
            }).then(function (r) {
              if (!r.ok) throw new Error('HTTP ' + r.status);
              return r.json();
            }).then(function (j) {
              shotDone();
              if (j && j.img) {
                var name = shotEsc(j.img);
                var url = '/shots/view?img=' + encodeURIComponent(j.img);
                // Keep the user in the 3D viewer (no auto-open tab); the sticky
                // toast carries View / annotate, All shots, and in-place Copy id.
                shotSay('<div>Snapshot saved: <b>' + name + '</b></div>' +
                  '<div class="shot-toast-actions">' +
                  '<a target="_blank" href="' + url + '">View / annotate</a>' +
                  '<a target="_blank" href="/shots/">All shots</a>' +
                  '<button type="button" data-copy-name>Copy id</button>' +
                  '</div>', true);
                // CLAIM-1017: wire the copy button after paint; stopPropagation
                // keeps the toast's click-to-dismiss from swallowing the tap.
                // Attribute selector (no #id): invisible to the dom_refs gate.
                // Bare `toast` here was a ReferenceError on every success
                // (the line-1188 local lives in pageComposite, not in this
                // scope) — it crashed the success toast AND masked as an
                // upload failure in telemetry. Always go through shotToastEl().
                var cb = shotToastEl().querySelector('[data-copy-name]');
                if (cb && !cb.__wired) {
                  cb.__wired = true;
                  cb.addEventListener('click', function (ev) {
                    if (ev && ev.stopPropagation) ev.stopPropagation();
                    var payload = (window.__shotsCopyText ? window.__shotsCopyText(j.img) : j.img);
                    copyText(payload, cb);
                  });
                }
              }
              else {
                TelemetryLog('error', 'snapshot: bad JSON reply');
                shotSay('Snapshot upload gave an unexpected reply. Check the server log and retry.', true);
              }
            }).catch(function (e) {
              var msg = String((e && e.message) || e);
              var noServer = /404|405|501|Failed to fetch|NetworkError|Load failed/.test(msg);
              if (noServer && saveLocalAndToast()) return;
              shotDone();
              TelemetryLog('error', 'snapshot upload: ' + msg);
              var hint = /404/.test(msg)
                ? ' The viewer is not served by <b>tools/serve.py</b> (plain static servers have no /shots API) &mdash; run <b>python3 tools/serve.py</b> and reload.'
                : /Failed to fetch|NetworkError|Load failed/.test(msg)
                  ? ' The server is unreachable &mdash; is <b>python3 tools/serve.py</b> still running?'
                  : '';
              shotSay('Snapshot upload failed (' + shotEsc(msg) + ').' + hint, true);
            });
          } catch (e) { shotDone(); TelemetryLog('error', 'snapshot: ' + e); }
        }
        // Full page (DOM + 3D) first; canvas-only fallback on any failure.
        pageComposite(function (pageBlob) {
          if (pageBlob) { doUpload(pageBlob, '-page'); return; }
          TelemetryLog('warn', 'snapshot: page composite failed, canvas-only fallback');
          // CLAIM-1025: same-task re-render before toBlob — the click-task
          // frame has composited away by now (black WebGPU readback).
          try { if (perfState.tier > 0) restoreFullQuality(false); renderNow(); } catch (_) {}
          canvas.toBlob(function (blob) { doUpload(blob, ''); }, 'image/png');
        });
      } catch (e) {
        try { b.__shotBusy = false; b.disabled = false; } catch (_) {}
        TelemetryLog('error', 'snapshot: ' + e);
        shotSay('Snapshot failed (' + shotEsc(String((e && e.message) || e)) + '). Reload the viewer and retry.', true);
      }
    });
  }

  function wireViewportTabs() {
    var ids = ['btn-vp-min', 'btn-vp-normal', 'btn-vp-full'];
    ids.forEach(function (id) {
      var b = $(id);
      if (!b || b.__nativeWired) return;
      b.__nativeWired = true;
      b.addEventListener('click', function () { setViewportMode(id); });
    });
    // CLAIM-1005: the only Escape-to-exit path lived in the unloaded legacy
    // main.js — dead code in production. Native owns it now so there is always
    // a way back from vp-full to the split layout (buttons + Escape).
    if (!document.__vpEscWired) {
      document.__vpEscWired = true;
      document.addEventListener('keydown', function (e) {
        try {
          if (e && e.key === 'Escape' && container && container.classList.contains('vp-full')) {
            setViewportMode('btn-vp-normal');
          }
        } catch (_) {}
      });
    }
    // Late-arriving transitionend: if the browser still animates a property on
    // the container (e.g. older cached CSS), converge one final sync.
    if (container && !container.__vpTransWired && window.addEventListener) {
      container.__vpTransWired = true;
      container.addEventListener('transitionend', function () { syncViewportSize(); });
    }
  }

  // CLAIM-1116: build identity as the header's third line. tools/serve.py
  // stamps /api/version from the serving tree's git HEAD (short hash +
  // commit UTC + dirty flag), so a phone screenshot of the title proves
  // which build rendered it. Plain static file servers have no API — the
  // "…" placeholder then stays, and any fetch failure is silent by
  // design (a version stamp must never break the 3D boot).
  // CLAIM-1153: the stamp renders in the viewer's LOCAL timezone (the
  // server ships UTC "YYYY-MM-DD HH:MM UTC"; fmtLocal3d already proved
  // the local pattern for stage lines in CLAIM-1141). Unparseable stamps
  // fall through verbatim — a version stamp must never break the 3D boot.
  // 12-hour wall-clock with AM/PM (user directive 2026-12-14); the numeric
  // offset stays so the zone is unambiguous.
  function fmtBuildLocal(utcStr) {
    try {
      var m = /^(\d{4})-(\d{2})-(\d{2})[ T](\d{2}):(\d{2})(?::(\d{2})(?:\.\d+)?)?(?: UTC|Z)$/.exec(String(utcStr || ''));
      if (!m) return String(utcStr);
      var d = new Date(Date.UTC(+m[1], +m[2] - 1, +m[3], +m[4], +m[5], +(m[6] || 0)));
      if (isNaN(d.getTime())) return String(utcStr);
      var p = function (n) { n = String(n); return n.length < 2 ? '0' + n : n; };
      var off = -d.getTimezoneOffset(), a = Math.abs(off); // minutes east of UTC
      var h24 = d.getHours(), ap = h24 < 12 ? 'AM' : 'PM', h12 = h24 % 12;
      if (h12 === 0) h12 = 12; // midnight and noon both render as 12
      return d.getFullYear() + '-' + p(d.getMonth() + 1) + '-' + p(d.getDate()) + ' ' +
        h12 + ':' + p(d.getMinutes()) + ' ' + ap +
        ' ' + (off >= 0 ? '+' : '-') + p(Math.floor(a / 60)) + ':' + p(a % 60);
    } catch (_) { try { return String(utcStr); } catch (__) { return ''; } }
  }
  // CLAIM-1154: dead-sidebar revival. Pure view-state mappers (no DOM, no
  // wasm), extracted + unit-pinned by viewer/tests/display_controls_test.js.
  // Camera presets: absolute view directions in degrees for
  // viz_camera_set_view(yaw, pitch). fit_to_bbox preserves yaw/pitch, so a
  // preset click = set_view + fit + present. Derived from the orbit basis
  // (eye = target + dist*(cp*cy, cp*sy, sp)): yaw -90 = -Y (front XZ),
  // yaw 0 = +X (side YZ), pitch 88.8 = overhead (top XY). The three
  // three-quarter views differ in azimuth/altitude like classic
  // iso/dimetric/trimetric down-the-corner shots.
  var CAM_PRESETS = {
    'cam-iso': [-40.1, 34.4],
    'cam-dimetric': [-45.0, 26.6],
    'cam-trimetric': [-30.0, 22.0],
    'cam-top': [0.0, 88.8],
    'cam-front': [-90.0, 0.0],
    'cam-side': [0.0, 0.0]
  };
  function camPresetAngles(id) {
    var a = CAM_PRESETS[id];
    return a ? [a[0], a[1]] : null;
  }
  // Feature Visibility Filter: checkbox state -> viz_set_feature_mask bits.
  // Bit N draws line_type N (Rust Panel::FEATURE_MASK_ALL = bits 0..21);
  // support covers 6 + brim 8, nozzle covers orifice 13 + toolhead 21.
  // Roles without a checkbox (9..12, reticle 14, debug 15..20) stay on:
  // the mask starts at ALL and only clears unchecked roles.
  function featureMaskFor(st) {
    var mask = 0x003FFFFF;
    if (!st.outer) mask &= ~(1 << 1);
    if (!st.inner) mask &= ~(1 << 2);
    if (!st.skin) mask &= ~(1 << 3);
    if (!st.infill) mask &= ~(1 << 4);
    if (!st.bridge) mask &= ~(1 << 5);
    if (!st.support) mask &= ~((1 << 6) | (1 << 8));
    if (!st.overhang) mask &= ~(1 << 7);
    if (!st.travel) mask &= ~(1 << 0);
    if (st.skirt === false) mask &= ~(1 << 9);
    if (st.aero === false) mask &= ~(1 << 10);
    if (st.hole === false) mask &= ~(1 << 11);
    if (st.brick === false) mask &= ~(1 << 12);
    if (!st.nozzle) mask &= ~((1 << 13) | (1 << 21));
    return mask >>> 0;
  }
  // Estimate true display/compositor refresh rate (Hz) from rAF frame intervals.
  // Uses the 20th percentile so dropped heavy frames do not pull the measured
  // hardware ceiling down while single jitter outliers cannot spike it upward.
  function estimateRefreshHz(deltasMs) {
    if (!deltasMs || !deltasMs.length) return 0;
    var valid = [];
    for (var i = 0; i < deltasMs.length; i++) {
      var d = deltasMs[i];
      if (typeof d === 'number' && isFinite(d) && d > 2.5 && d <= 45) valid.push(d);
    }
    if (valid.length < 8) return 0;
    valid.sort(function (a, b) { return a - b; });
    var fastDt = valid[Math.floor((valid.length - 1) * 0.20)];
    var raw = 1000 / fastDt;
    var std = [30, 48, 60, 72, 75, 90, 100, 120, 144, 165, 240];
    var best = Math.round(raw), bestErr = 1;
    for (var j = 0; j < std.length; j++) {
      var err = Math.abs(raw - std[j]) / std[j];
      if (err < bestErr) { bestErr = err; best = std[j]; }
    }
    var hz = bestErr <= 0.08 ? best : Math.round(raw);
    return Math.max(30, Math.min(240, hz));
  }
  // Dynamic GPU quality tier controller (0 = full .. 3 = 0.68x 1x-MSAA) with
  // fast step-down and hysteretic step-up cooldown to prevent oscillation.
  function stepPerfTier(state, frameDtMs, cpuMs, targetHz, nowMs) {
    var tier = (state && state.tier) || 0;
    var slowStreak = (state && state.slowStreak) || 0;
    var fastStreak = (state && state.fastStreak) || 0;
    var lastChangeMs = (state && state.lastChangeMs) || 0;
    var upCooldownMs = (state && state.upCooldownMs) || 900;
    var hz = Math.max(30, targetHz || 60);
    var budget = 1000 / hz;
    var slow = (frameDtMs > budget * 1.18) || (cpuMs > budget * 0.88);
    var fast = (frameDtMs <= budget * 1.06) && (cpuMs <= budget * 0.58);
    var changed = false;
    if (slow) {
      slowStreak += 1;
      fastStreak = 0;
      if (slowStreak >= 4 && tier < 3 && (nowMs - lastChangeMs >= 250 || lastChangeMs === 0)) {
        tier += 1;
        slowStreak = 0;
        lastChangeMs = nowMs;
        upCooldownMs = Math.min(4000, Math.round(upCooldownMs * 1.5));
        changed = true;
      }
    } else if (fast) {
      fastStreak += 1;
      slowStreak = 0;
      var need = Math.max(24, Math.round(hz * 0.6));
      if (fastStreak >= need && tier > 0 && nowMs - lastChangeMs >= upCooldownMs) {
        tier -= 1;
        fastStreak = 0;
        lastChangeMs = nowMs;
        changed = true;
      }
    } else {
      slowStreak = Math.max(0, slowStreak - 1);
    }
    return {
      tier: tier, slowStreak: slowStreak, fastStreak: fastStreak,
      lastChangeMs: lastChangeMs, upCooldownMs: upCooldownMs, changed: changed
    };
  }
  // Volumetric Fluid Dynamics & Kinodynamics card: checkbox state ->
  // viz_set_render_flags bits (Rust Panel::RENDER_*). Volumetric OFF
  // routes the panel through the LineList centerline pipeline; tube =
  // smooth lambert, squish = bridge/overhang mid-span sag, wave =
  // overhang ribs. Defaults (checked,checked,checked,unchecked) give
  // SMOOTH|DROOP = RENDER_FLAGS_DEFAULT.
  function renderFlagsFor(st) {
    var f = 0;
    if (st.tube) f |= 1;
    if (st.squish) f |= 2;
    if (st.wave) f |= 4;
    if (!st.volumetric) f |= 8;
    if (st.editor) f |= 16;
    if (st.realistic) f |= 32;
    return f;
  }
  // CLAIM-1156: lockstep stamp — the server/slicer commit AND the viewer
  // asset hash, each with its own local time, read from the same live tree
  // in one /api/version request so the halves cannot disagree. Missing
  // viewer fields (old server, plain static hosting) degrade to the
  // commit-only stamp. Pure view-state (no DOM), pinned by
  // viewer/tests/version_lockstep_test.js. Never throws: worst case the
  // commit-only stamp, never a blank boot.
  function formatBuildStamp(v) {
    try {
      var base = 'g' + v.commit + (v.dirty ? '*' : '') + ' · ' + fmtBuildLocal(v.built_utc);
      if (!v.viewer || v.viewer === 'unknown' || !v.viewer_built_utc) return base;
      return base + ' · ui ' + String(v.viewer).slice(0, 12) + ' · ' + fmtBuildLocal(v.viewer_built_utc);
    } catch (_) { try { return 'g' + v.commit; } catch (__) { return ''; } }
  }
  function wireBuildVersion() {
    var el = $('build-version');
    if (!el || !window.fetch) return;
    // Last-resort stamp: the API can be missing (plain static server) or
    // unreachable — never leave the "…" placeholder standing.
    function stampFallback() {
      try {
        if (el.textContent === '…' && document.lastModified) {
          el.textContent = 'local · ' + document.lastModified;
          el.title = 'Local file timestamp (no build API reached)';
        }
      } catch (_) {}
    }
    try {
      (isStaticPagesHost()
        ? fetch('./version.json', { cache: 'no-store' }).then(function (r2) {
            return (r2 && r2.ok) ? r2.json() : null;
          }).catch(function () { return null; })
        : fetch('/api/version', { cache: 'no-store' }).then(function (r) {
            if (r && r.ok) return r.json();
            return fetch('./version.json', { cache: 'no-store' }).then(function (r2) {
              return (r2 && r2.ok) ? r2.json() : null;
            }).catch(function () { return null; });
          })
      ).then(function (v) {
        if (!v || !v.commit || v.commit === 'unknown') { stampFallback(); return; }
        el.textContent = formatBuildStamp(v);
        if (v.mode === 'static-wasm') {
          var loadedTag = v.build_tag || v.commit;
          staticBuildTag = loadedTag;
          setInterval(function () {
            if (document.visibilityState !== 'visible') return;
            fetch('./version.json', { cache: 'no-store' }).then(function (r3) {
              return (r3 && r3.ok) ? r3.json() : null;
            }).then(function (nv) {
              if (!nv || !nv.commit) return;
              var nextTag = nv.build_tag || nv.commit;
              if (nextTag && nextTag !== loadedTag) {
                try {
                  if (navigator.serviceWorker && navigator.serviceWorker.getRegistration) {
                    navigator.serviceWorker.getRegistration().then(function (reg) { if (reg) reg.update(); });
                  }
                } catch (_) {}
                el.textContent = '\u21bb update ready (' + nv.commit + ') \u2014 tap to reload';
                el.style.cursor = 'pointer';
                el.style.color = '#50fa7b';
                el.onclick = function () { window.location.reload(); };
              }
            }).catch(function () {});
          }, 30000);
        }
      }).catch(function () { stampFallback(); });
    } catch (_) { stampFallback(); }
  }

  document.addEventListener('DOMContentLoaded', function () {
    try { coldT0 = performance.now(); } catch (_) {}
    startFpsLabel();
    wireBuildVersion();
    // Pure Rust/WASM WebGPU viewer: no Three.js fallback. When navigator.gpu is
    // absent (e.g. non-HTTPS LAN origin or browser without WebGPU), surface a
    // clear diagnostic overlay instead of loading legacy Three.js.
    if (!(navigator && navigator.gpu)) {
      hideBootVeil();
      var reason = window.isSecureContext
        ? 'Browser does not expose navigator.gpu (WebGPU required).'
        : 'Page is not a secure context — WebGPU requires https:// or http://localhost.';
      showError('WebGPU unavailable \u2014 tap for details', reason);
      TelemetryLog('error', 'native: ' + reason);
      return;
    }
    wireControls();
    wireGestures();
    wireResize();
    wireForeground();
    wireSlice();
    wireViewportTabs();
    wireSnapshot();
    wireActionHistory();
    wireHudToggle();
    initBenchmarkSuite();
    // loop toggle is wired in wireControls (idempotent guard included)
    boot();
  });

  // Modular WGSL FDM Print Defect Simulation controls (@group(3))
  (() => {
    const presetBtns = Array.from(document.querySelectorAll('[data-defect-preset]'));
    const bitChecks = Array.from(document.querySelectorAll('input[data-defect-bit]'));
    if (!presetBtns.length && !bitChecks.length) return;
    const syncDefectCheckboxes = () => {
      if (typeof W?.viz_get_defect_flags !== 'function') return;
      const mask = W.viz_get_defect_flags() >>> 0;
      bitChecks.forEach((cb) => {
        const bit = Number(cb.dataset.defectBit);
        cb.checked = ((mask >>> bit) & 1) !== 0;
      });
    };
    presetBtns.forEach((btn) => {
      btn.addEventListener('click', () => {
        const name = btn.dataset.defectPreset;
        presetBtns.forEach((b) => b.classList.toggle('active', b === btn));
        if (typeof W?.viz_set_defect_preset === 'function') {
          W.viz_set_defect_preset(name);
          syncDefectCheckboxes();
        }
      });
    });
    bitChecks.forEach((cb) => {
      cb.addEventListener('change', () => {
        let mask = 0;
        bitChecks.forEach((el) => {
          if (el.checked) mask |= (1 << Number(el.dataset.defectBit));
        });
        presetBtns.forEach((b) => b.classList.remove('active'));
        if (typeof W?.viz_set_defect_flags === 'function') {
          W.viz_set_defect_flags(mask >>> 0);
        }
      });
    });
  })();

})();
