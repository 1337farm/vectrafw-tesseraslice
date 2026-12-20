// Off-thread `.vir` parser & PT SAH BVH builder Web Worker.
// Loads the same Rust/WASM module (`./pkg/vectra_layer_viz.js`) in a dedicated
// worker thread, parses the `.vir` payload and builds the full analytic bead
// SAH BVH completely off the main UI thread, then transfers the raw `BvhNode`
// and `PtBead` `ArrayBuffer`s back to the main thread via zero-copy
// Transferable `postMessage`.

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

self.onmessage = async (ev) => {
  const msg = ev && ev.data;
  if (!msg || msg.type !== 'build_bvh') return;
  const { jobId, virBuffer, printedMask, pkgUrl } = msg;
  const t0 = performance.now();
  try {
    const mod = await ensureWasm(pkgUrl);
    if (typeof mod.viz_worker_build_vir_bvh !== 'function') {
      self.postMessage({
        type: 'bvh_error',
        jobId,
        error: 'viz_worker_build_vir_bvh export not present in WASM pkg',
      });
      return;
    }
    const bytes = new Uint8Array(virBuffer);
    const mask = (printedMask >>> 0) || 0x1ffe;
    const res = mod.viz_worker_build_vir_bvh(bytes, mask);
    const nodesU8 = res[0];
    const beadsU8 = res[1];
    const beadCount = res[2] >>> 0;
    const layerCount = res[3] >>> 0;
    const parseMs = Number(res[4]) || 0;
    const bvhMs = Number(res[5]) || 0;
    const totalMs = performance.now() - t0;
    const nodesBuffer = nodesU8.buffer;
    const beadsBuffer = beadsU8.buffer;
    self.postMessage(
      {
        type: 'bvh_ready',
        jobId,
        nodesBuffer,
        beadsBuffer,
        beadCount,
        layerCount,
        parseMs,
        bvhMs,
        totalMs,
      },
      [nodesBuffer, beadsBuffer],
    );
  } catch (err) {
    self.postMessage({
      type: 'bvh_error',
      jobId,
      error: String((err && err.message) || err || 'unknown worker error'),
    });
  }
};
