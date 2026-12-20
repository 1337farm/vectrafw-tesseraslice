// TesseraSlice Service Worker: enables offline / GitHub Pages / self-hosted static
// hosting with instant STL model caching and stale-while-revalidate WASM/app-shell
// updates. Heavy STL slicing runs in `slicer_worker.js` (Dedicated Web Worker),
// never inside the Service Worker, so long slices are never evicted by browser
// idle timers.

const SHELL_CACHE = 'tessera-shell-v1';
const MODEL_CACHE = 'tessera-models-v1';

const PRECACHE_URLS = [
  './',
  './index.html',
  './viewer_native.js',
  './compare_lab.js',
  './vir_worker.js',
  './slicer_worker.js',
  './manifest.json',
];

self.addEventListener('install', (event) => {
  event.waitUntil(
    caches.open(SHELL_CACHE).then((cache) =>
      Promise.allSettled(PRECACHE_URLS.map((u) => cache.add(u)))
    ).then(() => self.skipWaiting())
  );
});

self.addEventListener('activate', (event) => {
  const keep = new Set([SHELL_CACHE, MODEL_CACHE]);
  event.waitUntil(
    caches.keys().then((keys) =>
      Promise.all(keys.filter((k) => !keep.has(k)).map((k) => caches.delete(k)))
    ).then(() => self.clients.claim())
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

  // Cache-first for STL / 3MF / VIR model assets so repeated slicing & reloads are instant.
  if (isModelAsset(url.pathname)) {
    event.respondWith(
      caches.open(MODEL_CACHE).then(async (cache) => {
        const cached = await cache.match(req);
        if (cached) return cached;
        const resp = await fetch(req);
        if (resp && resp.ok) {
          cache.put(req, resp.clone()).catch(() => {});
        }
        return resp;
      })
    );
    return;
  }

  // Stale-while-revalidate for app shell & WASM bundles: instant startup + fresh deploys.
  event.respondWith(
    caches.open(SHELL_CACHE).then(async (cache) => {
      const cached = await cache.match(req);
      const netPromise = fetch(req).then((resp) => {
        if (resp && resp.ok) {
          cache.put(req, resp.clone()).catch(() => {});
        }
        return resp;
      }).catch(() => cached);
      return cached || netPromise;
    })
  );
});
