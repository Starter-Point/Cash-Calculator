// Service worker: застосунок відкривається й без мережі.
// Сторінка — спершу з мережі (оновлення приходять одразу); з кешу — якщо мережі нема,
// сервер відповів помилкою або не відповів за 3 с. Іконки й manifest — з кешу.
// /api і /cdn-cgi (вхід Cloudflare Access) не чіпаємо взагалі.
"use strict";
const CACHE = "kupury-v3";
const SHELL = [
  "/",
  "/ocr.js",
  "/manifest.webmanifest",
  "/icons/icon-192.png",
  "/icons/icon-512.png",
  "/icons/maskable-512.png",
  "/icons/apple-touch-icon.png",
  "/icons/favicon-32.png",
];

self.addEventListener("install", (e) => {
  e.waitUntil(caches.open(CACHE).then((c) => c.addAll(SHELL)).then(() => self.skipWaiting()));
});

self.addEventListener("activate", (e) => {
  e.waitUntil(
    caches.keys()
      .then((keys) => Promise.all(keys.filter((k) => k !== CACHE).map((k) => caches.delete(k))))
      .then(() => self.clients.claim())
  );
});

self.addEventListener("fetch", (e) => {
  const req = e.request;
  const url = new URL(req.url);
  if (req.method !== "GET" || url.origin !== location.origin) return;
  if (url.pathname.startsWith("/api/") || url.pathname.startsWith("/cdn-cgi/")) return;
  if (req.mode === "navigate") {
    e.respondWith(page(req));
    return;
  }
  e.respondWith(caches.match(req).then((hit) => hit || fetch(req)));
});

// застосунок — одна сторінка, тож будь-яка навігація віддає закешовану "/"
async function page(req) {
  const net = fetch(req).then(async (res) => {
    if (res.type === "opaqueredirect") return res;   // переадресацію віддаємо браузеру як є
    if (res.ok) {
      const copy = res.clone();
      caches.open(CACHE).then((c) => c.put("/", copy));
      return res;
    }
    // 5xx — сервер лежить; 404 — traefik, поки контейнер перезапускається
    return (await caches.match("/")) || res;
  });
  net.catch(() => {});
  const slow = new Promise((r) => setTimeout(r, 3000)).then(() => caches.match("/"));
  try {
    return (await Promise.race([net, slow])) || (await net);
  } catch (err) {
    const cached = await caches.match("/");
    if (cached) return cached;
    throw err;
  }
}
