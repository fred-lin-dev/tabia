// Garde toute l'application sur l'appareil. Complété par vite.config.js.
const VERSION = 'tabia-__VERSION__';
const FILES = __FILES__;

self.addEventListener('install', (e) => {
  self.skipWaiting(); // la page ouverte a déjà tout chargé, elle n'est pas dérangée
  e.waitUntil((async () => {
    // Ces noms changent avec leur contenu : on reprend la copie déjà présente,
    // pour ne pas retélécharger Stockfish à chaque mise à jour.
    const kept = new Map();
    for (const f of FILES.filter((f) => /^(assets|stockfish-)/.test(f))) {
      const old = await caches.match(f);
      if (old) kept.set(f, old);
    }
    const c = await caches.open(VERSION);
    await c.addAll(['./', ...FILES].filter((f) => !kept.has(f)).map((f) => new Request(f, { cache: 'reload' })));
    for (const [f, res] of kept) await c.put(f, res);
  })());
});

self.addEventListener('activate', (e) => {
  e.waitUntil((async () => {
    // D'autres applications partagent ce domaine : on ne touche qu'à nos copies.
    for (const k of await caches.keys()) if (k.startsWith('tabia-') && k !== VERSION) await caches.delete(k);
    await self.clients.claim();
  })());
});

self.addEventListener('fetch', (e) => {
  if (e.request.method !== 'GET' || new URL(e.request.url).origin !== location.origin) return;
  e.respondWith((async () => {
    const c = await caches.open(VERSION);
    return (await c.match(e.request, { ignoreSearch: true })) || fetch(e.request);
  })());
});
