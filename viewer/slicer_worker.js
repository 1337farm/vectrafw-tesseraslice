// Off-thread client-side WASM STL -> .vir slicer Web Worker.
// Loads the same Rust/WASM module (`./pkg/vectra_layer_viz.js`) as the main
// viewer and `vir_worker.js`, executes the exact `tessera_slicer` + `tessera_export`
// streaming pipeline completely client-side with zero server required, streams
// per-layer progress back via `postMessage`, and transfers the resulting `.vir`
// `ArrayBuffer` zero-copy back to the main thread.

let wasmMod = null;
let wasmInitPromise = null;

async function ensureWasm(pkgUrl) {
  if (wasmMod) return wasmMod;
  if (!wasmInitPromise) {
    wasmInitPromise = (async () => {
      const mod = await import(pkgUrl || './pkg/vectra_layer_viz.js');
      if (typeof mod.default === 'function') {
        await mod.default();
      }
      wasmMod = mod;
      return mod;
    })();
  }
  return wasmInitPromise;
}

function intentForGyroidMode(gyroidMode) {
  const base = 'fast prototype, structural';
  const m = String(gyroidMode || 'standard').trim().toLowerCase();
  if (!m || m === 'standard') return base;
  return base + ', gyroid:' + m;
}

self.onmessage = async (ev) => {
  const msg = ev && ev.data;
  if (!msg || msg.type !== 'slice_stl') return;
  const { jobId, stlBuffer, gyroidMode, intent, pkgUrl } = msg;
  const t0 = performance.now();
  try {
    const mod = await ensureWasm(pkgUrl);
    if (typeof mod.viz_worker_slice_stl !== 'function') {
      self.postMessage({
        type: 'slice_error',
        jobId,
        error: 'viz_worker_slice_stl export not present in WASM pkg (rebuild viewer/pkg)',
      });
      return;
    }
    const stlBytes = new Uint8Array(stlBuffer);
    const effectiveIntent = intent || intentForGyroidMode(gyroidMode);
    let lastPostTs = 0;
    let totalLayersEst = 0;

    const onProgress = (line) => {
      if (!line) return;
      let parsed = null;
      try {
        parsed = JSON.parse(String(line).trim());
      } catch (_) {
        return;
      }
      if (!parsed || typeof parsed !== 'object') return;
      const now = performance.now();
      if (parsed.total_layers) totalLayersEst = parsed.total_layers >>> 0;
      const isStage = parsed.event === 'stage';
      // Throttle per-layer UI messages to ~12 Hz so postMessage stays negligible.
      if (!isStage && now - lastPostTs < 80) return;
      lastPostTs = now;

      let pct = null;
      let message = parsed.message || '';
      if (typeof parsed.progress === 'number') {
        pct = Math.max(0, Math.min(100, Math.round(parsed.progress * 100)));
      } else if (typeof parsed.layer === 'number' && totalLayersEst > 0) {
        pct = Math.max(1, Math.min(99, Math.round(((parsed.layer + 1) / totalLayersEst) * 100)));
        if (!message) {
          message = 'Layer ' + (parsed.layer + 1) + '/' + totalLayersEst + ' (' + pct + '%)';
        }
      }
      self.postMessage({
        type: 'slice_progress',
        jobId,
        pct,
        message: message || (pct != null ? pct + '%' : 'Slicing...'),
      });
    };

    const res = mod.viz_worker_slice_stl(stlBytes, effectiveIntent, onProgress);
    const virU8 = res[0];
    const totalLayers = res[1] >>> 0;
    const totalPackets = res[2] >>> 0;
    const durationS = Number(res[3]) || 0;
    const filamentM = Number(res[4]) || 0;
    const triangleCount = res[5] >>> 0;
    const sliceMs = Number(res[6]) || (performance.now() - t0);
    const virBuffer = virU8.buffer;

    self.postMessage(
      {
        type: 'slice_complete',
        jobId,
        virBuffer,
        totalLayers,
        totalPackets,
        durationS,
        filamentM,
        triangleCount,
        sliceMs,
        totalMs: performance.now() - t0,
      },
      [virBuffer],
    );
  } catch (err) {
    self.postMessage({
      type: 'slice_error',
      jobId,
      error: String((err && err.message) || err || 'unknown WASM slicer error'),
    });
  }
};
