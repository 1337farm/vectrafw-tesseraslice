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
    var el = $('paf-text');
    if (el) el.textContent = String(msg || 'Loading...').split('\n').join(' ');
  }
  function hideLoading() { /* badge text restored by HUD sync below */ }
  window.showLoading = showLoading;

  // --- error badge: short status in #paf-text, full text on tap (CLAIM-990).
  // Failure call sites route through showError(short, full): the badge keeps
  // a short label, the dot goes red, and tapping the badge toggles the full
  // message. A later successful model load clears the error state.
  var lastErrorShort = null, lastErrorFull = null, errorExpanded = false, errorToggleWired = false;
  function showError(shortMsg, fullMsg) {
    lastErrorShort = String(shortMsg || 'Error');
    lastErrorFull = String(fullMsg || lastErrorShort);
    errorExpanded = false;
    var el = $('paf-text');
    if (el) {
      el.textContent = lastErrorShort;
      el.style.cursor = 'pointer';
      el.title = lastErrorFull;
      if (!errorToggleWired) {
        errorToggleWired = true;
        el.addEventListener('click', function () {
          if (!lastErrorFull) return;
          errorExpanded = !errorExpanded;
          el.textContent = errorExpanded ? lastErrorFull : lastErrorShort;
        });
      }
    }
    try {
      window.__statusError = true;
      var dot = $('paf-dot');
      if (dot) dot.style.background = '#ff5555';
    } catch (_) {}
  }
  function clearError() {
    lastErrorShort = null; lastErrorFull = null; errorExpanded = false;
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
  var playing = false;
  var speed = 1.0;
  var looping = false;
  var rafId = 0;
  var lastT = 0;
  var curLayer = 0, maxLayer = 0, curIntra1000 = 1000;
  var lastFileName = 'benchy.vir';

  function sizeCanvas() {
    var w = (container && container.clientWidth) || window.innerWidth || 800;
    var h = (container && container.clientHeight) || 400;
    if (canvas) { canvas.width = Math.max(1, w); canvas.height = Math.max(1, h); }
    return { w: Math.max(1, w), h: Math.max(1, h) };
  }

  function setText(id, v) { var el = $(id); if (el) el.textContent = v; }
  function setSliderMax(v) {
    var s = $('layer-slider'), vs = $('v-layer-slider');
    if (s) { s.max = String(v); }
    if (vs) { vs.max = String(v); }
    setText('current-layer-max', String(v));
  }

  // HUD format from Rust: "layer N/M · t=P% · OW (..)->(..) @z"
  // Same fields the smoke gate + bridge parse: layer-range-display,
  // current-layer-max, play-progress-display, current-layer-z, HUD text.
  function syncHud(hudText) {
    if (!hudText) return;
    var m = /layer (\d+)\/(\d+) · t=(\d+)%/.exec(hudText);
    if (m) {
      curLayer = parseInt(m[1], 10) - 1; maxLayer = parseInt(m[2], 10) - 1;
      var tPct = parseInt(m[3], 10) || 0;
      curIntra1000 = Math.round(tPct * 10);
      var lr = $('layer-range-display'), cm = $('current-layer-max');
      var pe = $('play-progress-display'), s = $('layer-slider'), vs = $('v-layer-slider');
      if (lr) lr.textContent = String(Math.max(0, curLayer));
      if (cm) cm.textContent = String(Math.max(0, maxLayer));
      if (pe) pe.textContent = tPct + '%';
      if (s) { s.max = String(Math.max(0, maxLayer)); s.value = String(Math.max(0, curLayer)); }
      if (vs) { vs.max = String(Math.max(0, maxLayer)); vs.value = String(Math.max(0, curLayer)); }
      var intra = $('intralayer-slider');
      if (intra) intra.value = String(curIntra1000);
    }
    var zm = /@([\d.]+)/.exec(hudText);
    if (zm) setText('current-layer-z', zm[1]);
    // role line -> feature HUD ("OW (a,b)->(c,d) @z")
    var feat = $('hud-active-feature'), paf = $('paf-text'), nozzle = $('hud-nozzle-pos');
    var line = hudText.split('·').slice(2).join('·').trim();
    if (feat && line) feat.textContent = line;
    if (paf && !window.__statusOverride && line) paf.textContent = line;
    if (nozzle && line) {
      var mm = /\((-?[\d.]+),(-?[\d.]+)\)->\((-?[\d.]+),(-?[\d.]+)\) @(-?[\d.]+)/.exec(line);
      if (mm) nozzle.textContent = 'X: ' + mm[3] + ' Y: ' + mm[4] + ' Z: ' + mm[5] + ' mm';
    }
  }

  function renderNow() {
    // Camera ops + layer scrub present synchronously: call render_now and
    // sync HUD in the same task (no one-frame lag like the old gated loop).
    try {
      if (W && ready) syncHud(W.viz_render_now());
    } catch (e) { /* render errors surface via telemetry below */ }
  }

  function setLayer(i, frac1) {
    if (!W || !ready) return;
    try {
      i = Math.max(0, Math.min(maxLayer, i | 0));
      syncHud(W.viz_set_layer(i));
      if (frac1 !== undefined) syncHud(W.viz_set_time_frac(Math.max(0, Math.min(1, frac1))));
      else renderNow();
    } catch (e) { TelemetryLog('warn', 'setLayer: ' + e); }
  }

  function TelemetryLog(level, msg) {
    try {
      if (window.Telemetry && Telemetry.log) Telemetry.log(level, 'native: ' + msg);
      else if (level === 'error') console.error('native: ' + msg);
    } catch (_) {}
  }

  function fetchFileWithFallbacks(paths) {
    return new Promise(function (resolve, reject) {
      var i = 0;
      (function next() {
        if (i >= paths.length) return reject(new Error('All fallback paths failed: ' + paths.join(', ')));
        var p = paths[i++];
        fetch(p, { cache: 'no-store' }).then(function (r) {
          if (!r.ok) throw new Error('HTTP ' + r.status);
          return r.arrayBuffer();
        }).then(function (buf) { resolve({ path: p, buffer: buf }); }, next)
        .catch(next);
      })();
    });
  }

  function loadBytesAsModel(fileName, arrayBuffer) {
    if (!W || !ready) return 'wasm not ready';
    var bytes = new Uint8Array(arrayBuffer);
    var res = W.viz_load_slot(0, fileName || 'stream.vir', bytes);
    lastFileName = fileName || lastFileName;
    setText('hud-file-name', lastFileName);
    var pill = $('hud-file-name-pill');
    if (pill) pill.textContent = lastFileName;
    booted = true;
    clearError();
    var n = 0;
    try { n = W.viz_layer_count(); } catch (_) {}
    maxLayer = Math.max(0, n - 1); curLayer = maxLayer; curIntra1000 = 1000;
    setSliderMax(maxLayer);
    var s = $('layer-slider'), vs = $('v-layer-slider'), intra = $('intralayer-slider');
    if (s) s.value = String(maxLayer);
    if (vs) vs.value = String(maxLayer);
    if (intra) intra.value = '1000';
    setText('play-progress-display', '100%');
    setLayer(maxLayer, 1.0);
    try { if (W.viz_camera_fit) { W.viz_camera_fit(); renderNow(); } } catch (e) {}
    window.__viewerReady = { file: lastFileName, layers: n, native: NATIVE_BUILD };
    return res;
  }
  window.loadAndDisplayFile = loadBytesAsModel;

  // --- WASM boot: dynamic import of the regenerated pkg, then GPU init ---
  function boot() {
    showLoading('Loading native renderer...');
    var bootFailed = function (e) {
      showError('Renderer failed \u2014 tap for details',
        'Native renderer failed to load: ' + (e && e.message || e));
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
      TelemetryLog('info', 'native wgpu backend ready: ' + info);
      window.__nativeWasm = W;
      fitAndPresent();
      autoload();
    }).catch(bootFailed);
  }

  function fitAndPresent() {
    try { if (W.viz_camera_fit) W.viz_camera_fit(); } catch (_) {}
    renderNow();
  }

  function autoload() {
    var virParam = null;
    try { virParam = new URLSearchParams(window.location.search).get('vir'); } catch (_) {}
    var paths = virParam ? [virParam] : ['/target/benchy.vir', 'benchy.vir', '/benchy.vir', '/viewer/benchy.vir', 'viewer/benchy.vir'];
    var name = virParam ? String(virParam).split('/').pop() : 'benchy.vir';
    showLoading('Streaming native spline stream ' + name + '...');
    fetchFileWithFallbacks(paths).then(function (r) {
      loadBytesAsModel(name, r.buffer);
      TelemetryLog('info', 'native: loaded ' + name);
    }).catch(function (err) {
      showError('Model fetch failed \u2014 tap for details', 'Model fetch failed: ' + err.message);
      TelemetryLog('error', 'native autoload failed: ' + err.message);
    });
  }

  // --- Controls: sliders / steps / play / speed / loop / cameras ---
  function wireControls() {
    var s = $('layer-slider'), vs = $('v-layer-slider'), intra = $('intralayer-slider');
    var onLayerInput = function (v) {
      var i = parseInt(v, 10) || 0;
      setLayer(i, (parseFloat(intra && intra.value) || 1000) / 1000);
    };
    if (s) s.addEventListener('input', function (e) { onLayerInput(e.target.value); if (vs) vs.value = e.target.value; });
    if (vs) vs.addEventListener('input', function (e) { onLayerInput(e.target.value); if (s) s.value = e.target.value; });
    if (intra) intra.addEventListener('input', function (e) {
      if (!W || !ready) return;
      try { syncHud(W.viz_set_time_frac(Math.max(0, Math.min(1, (parseFloat(e.target.value) || 0) / 1000)))); } catch (err) {}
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
      try { if (W && ready) W.viz_set_playing(p); } catch (_) {}
      if (playBtn) playBtn.innerHTML = p
        ? '<svg width="14" height="14" viewBox="0 0 16 16" fill="currentColor"><rect x="3" y="2" width="3.5" height="12" rx="1"/><rect x="9.5" y="2" width="3.5" height="12" rx="1"/></svg>'
        : '<svg width="14" height="14" viewBox="0 0 16 16" fill="currentColor"><polygon points="4,2 14,8 4,14"/></svg>';
      if (p) { lastT = performance.now(); cancelAnimationFrame(rafId); rafId = requestAnimationFrame(tick); }
      else cancelAnimationFrame(rafId);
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

    // camera presets: all fit for now (bbox-driven, matches Rust fit_to_bbox)
    var cams = ['cam-iso', 'cam-dimetric', 'cam-trimetric', 'cam-top', 'cam-front', 'cam-side'];
    cams.forEach(function (id) {
      var el = $(id);
      if (el) el.addEventListener('click', function () { fitAndPresent(); });
    });

    // file inputs
    var fp = $('file-picker');
    if (fp) fp.addEventListener('change', function (e) {
      var f = e.target.files && e.target.files[0];
      e.target.value = '';
      if (!f) return;
      showLoading('Loading ' + f.name + '...');
      f.arrayBuffer().then(function (buf) {
        loadBytesAsModel(f.name, buf);
      }).catch(function (err) { showError('Load failed \u2014 tap for details', 'Load failed: ' + err.message); TelemetryLog('error', 'native load failed: ' + err.message); });
    });
    var bl = $('btn-load-benchy-vir');
    if (bl) bl.addEventListener('click', function () { autoload(); });

    window.__nativeCtl = { setPlaying: setPlaying, setSpeed: setSpeed, step: step, setLayer: setLayer, renderNow: renderNow };
  }

  // --- pointer gestures -> viz_camera_* (drag orbit, wheel zoom, pinch, pan) ---
  function wireGestures() {
    if (!canvas) return;
    var pointers = new Map();
    var lastPinch = 0;
    canvas.style.touchAction = 'none';
    canvas.addEventListener('pointerdown', function (e) {
      try { canvas.setPointerCapture(e.pointerId); } catch (_) {}
      pointers.set(e.pointerId, { x: e.clientX, y: e.clientY, button: e.button, shift: e.shiftKey });
      if (pointers.size === 2) {
        var p = Array.from(pointers.values());
        lastPinch = Math.hypot(p[0].x - p[1].x, p[0].y - p[1].y);
      }
    });
    canvas.addEventListener('pointermove', function (e) {
      if (!pointers.has(e.pointerId) || !W || !ready) return;
      var prev = pointers.get(e.pointerId);
      var dx = e.clientX - prev.x, dy = e.clientY - prev.y;
      pointers.set(e.pointerId, { x: e.clientX, y: e.clientY, button: prev.button, shift: e.shiftKey });
      try {
        if (pointers.size === 2) {
          var p = Array.from(pointers.values());
          var d = Math.hypot(p[0].x - p[1].x, p[0].y - p[1].y);
          if (lastPinch > 0 && d > 0) W.viz_camera_zoom((d - lastPinch) / 120);
          lastPinch = d;
          renderNow();
        } else if (e.shiftKey || e.button === 2) {
          W.viz_camera_pan(dx, dy, canvas.height || 400);
          renderNow();
        } else {
          W.viz_camera_drag(dx, dy);
          renderNow();
        }
      } catch (err) {}
    });
    var up = function (e) { pointers.delete(e.pointerId); lastPinch = 0; };
    canvas.addEventListener('pointerup', up);
    canvas.addEventListener('pointercancel', up);
    canvas.addEventListener('wheel', function (e) {
      e.preventDefault();
      if (!W || !ready) return;
      try { W.viz_camera_zoom(-e.deltaY / 120); renderNow(); } catch (_) {}
    }, { passive: false });
    canvas.addEventListener('contextmenu', function (e) { e.preventDefault(); });
  }

  // --- rAF playback loop: viz_tick advances time, HUD syncs DOM ---
  function tick(now) {
    if (!playing) return;
    rafId = requestAnimationFrame(tick);
    var dt = Math.min(0.05, (now - lastT) / 1000 || 0.016);
    lastT = now;
    if (!W || !ready) return;
    try {
      var hud = W.viz_tick(dt * (speed || 1));
      syncHud(hud);
      var fb = $('hud-fps');
      if (fb) fb.textContent = Math.round(1 / Math.max(1e-3, dt)) + ' FPS';
    } catch (err) {}
  }

  function wireResize() {
    var sz = function () {
      var s = sizeCanvas();
      if (W && ready) { try { W.viz_resize(s.w, s.h); renderNow(); } catch (_) {} }
    };
    window.addEventListener('resize', sz);
    window.addEventListener('orientationchange', function () { setTimeout(sz, 200); });
    if (window.ResizeObserver && container) {
      var ro = new ResizeObserver(function () { sz(); });
      ro.observe(container);
    }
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
          var z = dv.getFloat32(off + 24 + v * 12 + 8, true);
          if (z < zMin) zMin = z;
          if (z > zMax) zMax = z;
        }
        off += 50;
      }
      if (!isFinite(zMin)) return null;
      return { zMin: zMin, zMax: zMax };
    } catch (_) { return null; }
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

  function sliceAndLoad(file) {
    var label = file ? file.name : 'benchy.stl (server default)';
    showLoading('Slicing ' + label + '...');
    var t0 = performance.now();
    fetch('/api/slice/status').then(function (r) { return r.json(); }).catch(function () { return {}; }).then(function (status) {
      var h = status.layer_height_mm || 0.228;
      var name = 'benchy.stl', buf = undefined;
      var chain = Promise.resolve();
      if (file) {
        name = file.name;
        chain = file.arrayBuffer().then(function (ab) {
          buf = ab;
          return { zb: parseStlZBounds(ab), name: name };
        });
      } else {
        chain = Promise.resolve({ zb: null, name: name });
      }
      return chain.then(function (info) {
        var q = '/api/slice/start?' + (file ? 'name=' + encodeURIComponent(info.name) : 'default=benchy');
        return fetch(q, { method: 'POST', body: buf || undefined }).then(function (r) {
          if (!r.ok) throw new Error('HTTP ' + r.status);
          return r.json();
        }).then(function (sj) {
          return streamSliceProgress(sj.job, label).then(function () { return sj; });
        });
      });
    }).then(function (sj) {
      return fetch('/api/slice/result?job=' + encodeURIComponent(sj.job)).then(function (r) {
        if (!r.ok) throw new Error('HTTP ' + r.status);
        return r.arrayBuffer();
      }).then(function (ab) {
        loadBytesAsModel((sj.out_name || 'slice.vir'), ab);
        try { window.lastSliceVir = { name: (sj.out_name || 'slice.vir'), blob: new Blob([ab]) }; } catch (_) {}
        var sb = $('btn-save-vir');
        if (sb) sb.disabled = false;
        var dt = ((performance.now() - t0) / 1000).toFixed(2);
        var dv = $('meta-slice-duration-val');
        if (dv) dv.textContent = dt + 's (Tessera)';
        TelemetryLog('info', 'native sliced ' + label + ' in ' + dt + 's');
      });
    }).catch(function (err) {
      showError('Slice failed \u2014 tap for details', 'Slice failed: ' + err.message);
      TelemetryLog('error', 'native slice failed: ' + err.message);
    });
  }

  function wireSlice() {
    var fs = $('file-stl');
    if (fs) fs.addEventListener('change', function (e) {
      var f = e.target.files && e.target.files[0];
      e.target.value = '';
      if (f) sliceAndLoad(f);
    });
    var bb = $('btn-slice-benchy');
    if (bb) bb.addEventListener('click', function () { sliceAndLoad(null); });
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
    // benchmark buttons intentionally unwired in native v1 (server slice paths, no THREE): keep inert, no errors
  }

  function wireViewportTabs() {
    var modes = { 'btn-vp-min': 'vp-min', 'btn-vp-normal': '', 'btn-vp-full': 'vp-full' };
    Object.keys(modes).forEach(function (id) {
      var b = $(id);
      if (!b || b.__nativeWired) return;
      b.__nativeWired = true;
      b.addEventListener('click', function () {
        if (!container) return;
        container.classList.remove('vp-min', 'vp-full');
        if (modes[id]) container.classList.add(modes[id]);
        ['btn-vp-min', 'btn-vp-normal', 'btn-vp-full'].forEach(function (o) {
          var ob = $(o);
          if (ob) ob.classList.toggle('active', o === id);
        });
        setTimeout(function () {
          var s = sizeCanvas();
          if (W && ready) { try { W.viz_resize(s.w, s.h); renderNow(); } catch (_) {} }
        }, 60);
      });
    });
  }

  document.addEventListener('DOMContentLoaded', function () {
    wireControls();
    wireGestures();
    wireResize();
    wireSlice();
    wireViewportTabs();
    // loop toggle is wired in wireControls (idempotent guard included)
    boot();
  });
})();
