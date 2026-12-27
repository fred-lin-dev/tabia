// Garde toute l'application sur l'appareil. Complété par vite.config.js.
const VERSION = 'tabia-__VERSION__';
const FILES = __FILES__;

self.addEventListener('install', (e) => {
  self.skipWaiting(); // la page ouverte a déjà tout chargé, elle n'est pas dérangée
  e.waitUntil(caches.open(VERSION).then((c) => c.addAll(['./', ...FILES].map((f) => new Request(f, { cache: 'reload' })))));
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
