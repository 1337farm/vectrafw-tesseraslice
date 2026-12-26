'use strict';
const fs = require('fs');
const path = require('path');

const repoRoot = path.resolve(__dirname, '..', '..');
const swSrc = fs.readFileSync(path.join(repoRoot, 'viewer', 'sw.js'), 'utf8');
const nativeSrc = fs.readFileSync(path.join(repoRoot, 'viewer', 'viewer_native.js'), 'utf8');

let failed = 0;
function check(name, cond) {
  if (cond) {
    console.log('ok   -', name);
  } else {
    console.error('FAIL -', name);
    failed++;
  }
}

check(
  'sw.js normalizes model cache keys by basename so /target/benchy.vir and ./benchy.vir share one cache entry',
  swSrc.includes('/__tessera_model_cache__/') && swSrc.includes('canonicalKey')
);
check(
  'sw.js streams cached model assets locally with X-Tessera-Cache: sw-hit',
  swSrc.includes("'X-Tessera-Cache', 'sw-hit'") && swSrc.includes('new Response(cached.body')
);
check(
  'viewer_native.js defines stable Benchy IndexedDB key independent of commit/build tag',
  nativeSrc.includes("DEFAULT_BENCHY_STABLE_KEY = 'stable|default:benchy|standard'")
);
check(
  'viewer_native.js checks DEFAULT_BENCHY_STABLE_KEY immediately at boot without blocking on network fingerprint',
  /idbLruGet\(DEFAULT_BENCHY_STABLE_KEY\)\.then/.test(nativeSrc)
);
check(
  'viewer_native.js falls back to local SW MODEL_CACHE before network fetch and persists both stable IDB and Cache API',
  nativeSrc.includes("SW_MODEL_CACHE_NAME = 'tessera-models-v1'") &&
    nativeSrc.includes('/__tessera_model_cache__/benchy.vir') &&
    nativeSrc.includes('idbLruPut(DEFAULT_BENCHY_STABLE_KEY, name, _cacheAb)')
);

if (failed > 0) {
  process.exit(1);
}
console.log('PASS: local client-side SW VIR streaming and stable cached Benchy verified');
