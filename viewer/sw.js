// TesseraSlice Service Worker: enables offline / GitHub Pages / self-hosted static
// hosting with instant STL model caching and atomic JS+WASM shell updates.
// Heavy STL slicing runs in `slicer_worker.js` (Dedicated Web Worker), never
// inside the Service Worker, so long slices are never evicted by browser timers.
//
// `scripts/build-gh-pages.sh` stamps `__BUILD_TAG__` with `<commit>-<profile>`
// on every build. Because `sw.js` is served with `Cache-Control: no-cache`,
// any new build installs a fresh atomic `SHELL_CACHE` containing the matching
// HTML/JS/WASM set while preserving `MODEL_CACHE` (cached STLs/VIRs).

const SHELL_CACHE = 'tessera-shell-__BUILD_TAG__';
const MODEL_CACHE = 'tessera-models-v1';

const PRECACHE_URLS = [
  './',
  './index.html',
  './viewer_native.js',
  './compare_lab.js',
  './shots_copy.js',
  './shots_local.js',
  './vir_worker.js',
  './slicer_worker.js',
  './pkg/vectra_layer_viz.js',
  './pkg/vectra_layer_viz_bg.wasm',
  './manifest.json',
];

function broadcastLog(msg) {
  self.clients.matchAll({ type: 'window', includeUncontrolled: true }).then((clients) => {
    for (const c of clients) {
      try { c.postMessage({ type: 'sw_log', msg }); } catch (_) {}
    }
  }).catch(() => {});
}

self.addEventListener('install', (event) => {
  event.waitUntil(
    caches.open(SHELL_CACHE).then((cache) =>
      Promise.allSettled(PRECACHE_URLS.map((u) => cache.add(u)))
    ).then(() => {
      broadcastLog('[SW] Installed atomic shell cache: ' + SHELL_CACHE);
      return self.skipWaiting();
    })
  );
});

self.addEventListener('activate', (event) => {
  const keep = new Set([SHELL_CACHE, MODEL_CACHE]);
  event.waitUntil(
    caches.keys().then((keys) =>
      Promise.all(keys.filter((k) => !keep.has(k)).map((k) => caches.delete(k)))
    ).then(() => {
      broadcastLog('[SW] Active (' + SHELL_CACHE + '); preserved ' + MODEL_CACHE);
      return self.clients.claim();
    })
  );
});

function isModelAsset(pathname) {
  return /\.(stl|3mf|vir)$/i.test(pathname);
}

self.addEventListener('fetch', (event) => {
  const req = event.request;
  if (req.method !== 'GET') return;
  const url = new URL(req.url);
  if (url.origin !== self.location.origin) return;

  // Never intercept local dev server API routes (/api/*).
  if (url.pathname.startsWith('/api/')) return;

  // Network-first for version.json so self-hosted auto-rebuilds show up immediately.
  if (url.pathname.endsWith('/version.json')) {
    event.respondWith(
      fetch(req, { cache: 'no-store' }).catch(() => caches.match(req))
    );
    return;
  }

  // Network-first for HTML navigation requests so new GitHub Pages deploys
  // pick up updated index.html and cache-busted script URLs on the very first reload
  // instead of serving a stale shell cache (e.g. old IndexedDB .vir reader code).
  if (req.mode === 'navigate' || url.pathname.endsWith('/') || url.pathname.endsWith('/index.html')) {
    event.respondWith(
      caches.open(SHELL_CACHE).then((cache) =>
        fetch(req, { cache: 'no-cache' })
          .then((resp) => {
            if (resp && resp.ok) {
              cache.put(req, resp.clone()).catch(() => {});
            }
            return resp;
          })
          .catch(() => cache.match(req).then((c) => c || caches.match(req)))
      )
    );
    return;
  }

  // Cache-first for STL / 3MF / VIR model assets so repeated slicing & reloads stream
  // locally from the client-side Service Worker cache (0 network bytes).
  // Normalize cache key by basename so /target/benchy.vir, ./benchy.vir, and /benchy.vir
  // all hit the exact same cached Benchy/model entry.
  if (isModelAsset(url.pathname)) {
    const shortName = (url.pathname.split('/').pop() || url.pathname).toLowerCase();
    const canonicalKey = new Request(self.location.origin + '/__tessera_model_cache__/' + shortName);
    event.respondWith(
      caches.open(MODEL_CACHE).then(async (cache) => {
        const cached = (await cache.match(canonicalKey)) || (await cache.match(req));
        if (cached) {
          broadcastLog('[SW] Local model stream HIT: ' + shortName);
          const headers = new Headers(cached.headers);
          headers.set('X-Tessera-Cache', 'sw-hit');
          return new Response(cached.body, {
            status: cached.status,
            statusText: cached.statusText,
            headers,
          });
        }
        const resp = await fetch(req);
        if (resp && resp.ok) {
          cache.put(canonicalKey, resp.clone()).catch(() => {});
          broadcastLog('[SW] Model fetched & cached: ' + shortName);
        }
        return resp;
      })
    );
    return;
  }

  // Atomic versioned shell cache: serve from this SW's matched JS+WASM cache first,
  // populating on miss so a tab never mixes old JS glue with a new WASM binary.
  const isWasm = url.pathname.endsWith('.wasm');
  event.respondWith(
    caches.open(SHELL_CACHE).then(async (cache) => {
      const cached = await cache.match(req);
      if (cached) {
        if (isWasm) broadcastLog('[SW] WASM cache HIT: ' + (url.pathname.split('/').pop() || 'wasm'));
        return cached;
      }
      const resp = await fetch(req);
      if (resp && resp.ok) {
        cache.put(req, resp.clone()).catch(() => {});
        if (isWasm) broadcastLog('[SW] WASM fetched & cached: ' + (url.pathname.split('/').pop() || 'wasm'));
      }
      return resp;
    })
  );
});
