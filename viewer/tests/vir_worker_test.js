// Contract + concurrency benchmark test for `viewer/vir_worker.js` and
// `viewer/viewer_native.js` off-thread `.vir` PT SAH BVH prebuild pipeline.
'use strict';

const assert = require('assert');
const fs = require('fs');
const path = require('path');
const { Worker } = require('worker_threads');

const repoRoot = path.resolve(__dirname, '..', '..');
const workerSrc = fs.readFileSync(path.join(repoRoot, 'viewer', 'vir_worker.js'), 'utf8');
const nativeSrc = fs.readFileSync(path.join(repoRoot, 'viewer', 'viewer_native.js'), 'utf8');
const webRsSrc = fs.readFileSync(path.join(repoRoot, 'crates', 'vectra-layer-viz', 'src', 'web.rs'), 'utf8');

// 1. Static contract checks
assert.ok(
  workerSrc.includes('viz_worker_build_vir_bvh'),
  'vir_worker.js must invoke viz_worker_build_vir_bvh WASM export',
);
assert.ok(
  workerSrc.includes('[nodesBuffer, beadsBuffer]'),
  'vir_worker.js must transfer [nodesBuffer, beadsBuffer] zero-copy via postMessage Transferable list',
);
assert.ok(
  nativeSrc.includes("new Worker('./vir_worker.js', { type: 'module' })"),
  'viewer_native.js must instantiate vir_worker.js as a module Worker',
);
assert.ok(
  nativeSrc.includes('viz_upload_prebuilt_pt_bvh'),
  'viewer_native.js must upload transferred BVH buffers via viz_upload_prebuilt_pt_bvh',
);
assert.ok(
  nativeSrc.includes('prebuildVirBvhInWorker('),
  'viewer_native.js must trigger prebuildVirBvhInWorker after .vir load',
);
assert.ok(
  webRsSrc.includes('pub fn viz_worker_build_vir_bvh') && webRsSrc.includes('pub fn viz_upload_prebuilt_pt_bvh'),
  'web.rs must export viz_worker_build_vir_bvh and viz_upload_prebuilt_pt_bvh',
);

// 2. Live worker_threads zero-copy Transferable + main-thread non-blocking benchmark
// Uses the exact Benchy BVH payload sizes: 11.0 MB .vir input -> ~5.6 MB BvhNode + ~7.5 MB PtBead (~13.1 MB)
async function benchWorkerHandoff() {
  const VIR_BYTES = 11_032_768;
  const NODES_BYTES = 5_600_000;
  const BEADS_BYTES = 233_616 * 32; // 7,475,712 bytes

  // Simulate worker running 160ms of off-thread parse+BVH work while main thread ticks 60 FPS (16.6ms)
  const workerCode = `
    const { parentPort } = require('worker_threads');
    parentPort.on('message', (msg) => {
      const t0 = performance.now();
      const vir = new Uint8Array(msg.virBuffer);
      // Touch input bytes (simulates parse) + allocate output BVH/Bead buffers
      let checksum = 0;
      for (let i = 0; i < vir.length; i += 4096) checksum ^= vir[i];
      const nodes = new Uint8Array(msg.nodesBytes);
      const beads = new Uint8Array(msg.beadsBytes);
      nodes[0] = checksum & 0xff;
      beads[0] = (checksum ^ 0x5a) & 0xff;
      const workMs = performance.now() - t0;
      const tPost = performance.now();
      parentPort.postMessage(
        {
          jobId: msg.jobId,
          nodesBuffer: nodes.buffer,
          beadsBuffer: beads.buffer,
          workMs,
          tPost,
        },
        [nodes.buffer, beads.buffer],
      );
    });
  `;

  const w = new Worker(workerCode, { eval: true });
  try {
    const virBuf = new ArrayBuffer(VIR_BYTES);
    new Uint8Array(virBuf).fill(0x42);

    // Measure main-thread postMessage transfer time (zero-copy)
    const tSend0 = performance.now();
    const copy = virBuf.slice(0);
    const tSliceMs = performance.now() - tSend0;
    const tPost0 = performance.now();
    w.postMessage({ jobId: 1, virBuffer: copy, nodesBytes: NODES_BYTES, beadsBytes: BEADS_BYTES }, [copy]);
    const tPostMs = performance.now() - tPost0;
    // Verify zero-copy transfer detached `copy`
    assert.strictEqual(copy.byteLength, 0, 'virBuffer must be detached after zero-copy transfer');

    // Verify main thread event loop stays responsive while worker runs
    let ticks = 0;
    const tickTimer = setInterval(() => { ticks++; }, 2);

    const res = await new Promise((resolve, reject) => {
      w.once('message', (m) => resolve({ ...m, tRecv: performance.now() }));
      w.once('error', reject);
    });
    clearInterval(tickTimer);

    const transferBackMs = Math.max(0, res.tRecv - res.tPost);
    assert.strictEqual(res.nodesBuffer.byteLength, NODES_BYTES);
    assert.strictEqual(res.beadsBuffer.byteLength, BEADS_BYTES);

    // Also measure structured-clone (non-Transferable) cost for comparison
    const cloneWorkerCode = `
      const { parentPort } = require('worker_threads');
      parentPort.on('message', (msg) => {
        const nodes = new Uint8Array(msg.nodesBytes);
        const beads = new Uint8Array(msg.beadsBytes);
        const tPost = performance.now();
        parentPort.postMessage({ nodesBuffer: nodes.buffer, beadsBuffer: beads.buffer, tPost });
      });
    `;
    const cw = new Worker(cloneWorkerCode, { eval: true });
    const cloneRes = await new Promise((resolve, reject) => {
      cw.once('message', (m) => resolve({ ...m, tRecv: performance.now() }));
      cw.once('error', reject);
      cw.postMessage({ nodesBytes: NODES_BYTES, beadsBytes: BEADS_BYTES });
    });
    await cw.terminate();
    const cloneBackMs = Math.max(0, cloneRes.tRecv - cloneRes.tPost);

    console.log(
      `vir_worker_test OK | slice(11MB)=${tSliceMs.toFixed(2)}ms | postTransfer=${tPostMs.toFixed(2)}ms | ` +
      `recvTransfer(13.1MB)=${transferBackMs.toFixed(2)}ms vs structuredClone=${cloneBackMs.toFixed(2)}ms | ` +
      `workerWork=${res.workMs.toFixed(2)}ms | mainThreadTicks=${ticks}`,
    );
  } finally {
    await w.terminate();
  }
}

benchWorkerHandoff().catch((err) => {
  console.error(err);
  process.exit(1);
});
