// wgpu viewer bridge (Track 5 Step A)
// Loaded after main.js; wires the Rust WASM viz_* exports into the existing
// THREE.js viewer lifecycle so the wgpu path can run in parallel.
(function () {
  'use strict';

  var wgpuWasmReady = false;
  var wgpuActive = false;
  var wgpuModule = null;
  var wgpuLastW = 0;
  var wgpuLastH = 0;

  function log(level, msg) {
    if (window.Telemetry && Telemetry.log) {
      Telemetry.log(level, msg);
    } else {
      console[level === 'error' ? 'error' : level === 'warn' ? 'warn' : 'info'](msg);
    }
  }

  function initWgpuViewer() {
    if (wgpuWasmReady) return;
    var thisSrc = document.currentScript && document.currentScript.src ? document.currentScript.src : '';
    var base = thisSrc
      ? new URL('./vectra_layer_viz.js', thisSrc).href
      : (document.querySelector('script[src*="vectra_layer_viz"]') && document.querySelector('script[src*="vectra_layer_viz"]').src) || '';
    if (!base) { log('warn', 'wgpu_bridge: no pkg glue found, staying inert'); return; }
    Promise.resolve().then(function () { return import(base); }).then(function (mod) {
      wgpuModule = mod;
      try {
        var container = document.getElementById('viewport-container');
        var w = container && container.clientWidth || window.innerWidth || 800;
        var h = container && container.clientHeight || 400;
        wgpuModule.viz_init_gpu('webgl-canvas', w, h).then(function (s) {
          wgpuWasmReady = true; wgpuActive = true; wgpuLastW = w; wgpuLastH = h;
          log('info', 'wgpu viewer backend ready: ' + s);
          if (wgpuModule.viz_camera_fit) wgpuModule.viz_camera_fit();
          if (wgpuModule.viz_render_now) wgpuModule.viz_render_now();
        }).catch(function (e) { log('warn', 'wgpu init rejected: ' + e); });
      } catch (e) { log('warn', 'wgpu init exception: ' + e); }
    }).catch(function (e) { log('warn', 'wgpu module import failed: ' + e); });
  }

  function overrideCameraFns() {
    if (!window || !window.setIsometricCamera) return;
    var oi = window.setIsometricCamera, od = window.setDimetricCamera, ot = window.setTrimetricCamera;
    window.setIsometricCamera = function (cx, cy, cz, dist) {
      if (wgpuActive && wgpuModule && wgpuModule.viz_camera_fit) { wgpuModule.viz_camera_fit(); if (wgpuModule.viz_render_now) wgpuModule.viz_render_now(); }
      if (oi) oi.call(window, cx, cy, cz, dist);
    };
    window.setDimetricCamera = function (cx, cy, cz, dist) {
      if (wgpuActive && wgpuModule && wgpuModule.viz_camera_fit) { wgpuModule.viz_camera_fit(); if (wgpuModule.viz_render_now) wgpuModule.viz_render_now(); }
      if (od) od.call(window, cx, cy, cz, dist);
    };
    window.setTrimetricCamera = function (cx, cy, cz, dist) {
      if (wgpuActive && wgpuModule && wgpuModule.viz_camera_fit) { wgpuModule.viz_camera_fit(); if (wgpuModule.viz_render_now) wgpuModule.viz_render_now(); }
      if (ot) ot.call(window, cx, cy, cz, dist);
    };
  }

  function interposeAnimate() {
    if (!window || !window.animate) return;
    var oa = window.animate;
    window.animate = function (now) {
      requestAnimationFrame(window.animate);
      var dt = Math.min(0.05, (now - (window.__lastFrameTime || now)) * 0.001);
      window.__lastFrameTime = now;
      var active = false;
      if (window.Playback && window.Playback.isPlaying) { if (window.Playback.step) window.Playback.step(dt); window.__needsRender = true; active = true; }
      if (wgpuActive && wgpuModule) {
        if (wgpuModule.viz_tick) { try { var s = wgpuModule.viz_tick(dt); if (typeof s === 'string') { window.__wgpuHudText = s; updateHudFromWgpu(s); } } catch (e) { log('warn', 'viz_tick err: ' + e); } }
        active = true;
      }
      if (window.controls && window.controls.update && !wgpuActive) { if (window.controls.update()) window.__needsRender = true; active = true; }
      if (window.__needsRender) {
        window.__needsRender = false;
        if (!wgpuActive && window.renderer && window.scene && window.camera) window.renderer.render(window.scene, window.camera);
        window.__frameCount = (window.__frameCount || 0) + 1;
      }
      var fb = document && document.getElementById('hud-fps');
      if (fb && now - (window.__lastFpsTime || now) >= 400) {
        if (active || window.__frameCount > 0) { fb.textContent = Math.round((window.__frameCount * 1000) / (now - (window.__lastFpsTime || now))) + ' FPS'; }
        else fb.textContent = '∞ FPS (Idle)';
        window.__frameCount = 0; window.__lastFpsTime = now;
      }
    };
  }

  function updateHudFromWgpu(hudText) {
    if (!hudText) return;
    var m = hudText.match(/layer (\d+)\/(\d+) · t=(\d+)%/);
    if (m) {
      var li = parseInt(m[1], 10) - 1, maxL = parseInt(m[2], 10) - 1, tPct = parseInt(m[3], 10);
      var lr = document.getElementById('layer-range-display'), cm = document.getElementById('current-layer-max');
      var ze = document.getElementById('current-layer-z'), pe = document.getElementById('play-progress-display');
      if (lr) lr.textContent = String(li);
      if (cm) cm.textContent = String(maxL);
      if (pe) pe.textContent = tPct + '%';
      var zm = hudText.match(/@([\d.]+)/);
      if (ze && zm) ze.textContent = zm[1];
    }
  }

  function gatewayLoadAndDisplayFile() {
    if (!window || !window.loadAndDisplayFile) return;
    var orig = window.loadAndDisplayFile;
    window.loadAndDisplayFile = function (fileName, arrayBuffer) {
      var isVir = typeof fileName === 'string' && fileName.toLowerCase().indexOf('.vir') !== -1;
      if (wgpuActive && wgpuModule && isVir && arrayBuffer) {
        try {
          var bytes = new Uint8Array(arrayBuffer), name = fileName || 'stream.vir';
          var s = wgpuModule.viz_load_slot(0, name, bytes);
          if (typeof s === 'string') { window.__wgpuLoadResult = s; updateHudFromWgpu(s); }
        } catch (e) { log('warn', 'viz_load_slot err: ' + e); }
      }
      if (orig) orig.call(window, fileName, arrayBuffer);
    };
  }

  function boot() { overrideCameraFns(); interposeAnimate(); gatewayLoadAndDisplayFile(); try { initWgpuViewer(); } catch (e) { log('warn', 'wgpu bridge boot skipped: ' + e); } }

  if (document.readyState === 'complete' || document.readyState === 'interactive') setTimeout(boot, 0);
  else document.addEventListener('DOMContentLoaded', boot, false);
})();
