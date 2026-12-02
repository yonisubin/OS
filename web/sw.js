// Service worker: cache the app and the OS image for offline use. The
// cache name includes the build version (written by `cargo xtask web`).
const VERSION = "__RUX32_VERSION__";
const CACHE = "rux32-" + VERSION;
const FILES = [
  "./", "index.html", "style.css", "terminal.js", "display.js", "app.js", "worker.js",
  "manifest.json", "icon.svg", "version.json", "rux-emu.wasm", "kernel.elf", "disk.sparse",
];

self.addEventListener("install", (e) => {
  e.waitUntil(caches.open(CACHE).then((c) => c.addAll(FILES)).then(() => self.skipWaiting()));
});

self.addEventListener("activate", (e) => {
  e.waitUntil(
    caches.keys()
      .then((keys) => Promise.all(keys.filter((k) => k !== CACHE).map((k) => caches.delete(k))))
      .then(() => self.clients.claim()),
  );
});

self.addEventListener("fetch", (e) => {
  if (e.request.method !== "GET") return;
  const url = new URL(e.request.url);
  if (url.origin !== location.origin) return;
  // version.json: network first so updates are noticed; everything else
  // cache first.
  if (url.pathname.endsWith("version.json")) {
    e.respondWith(fetch(e.request).catch(() => caches.match(e.request)));
    return;
  }
  e.respondWith(caches.match(e.request).then((r) => r || fetch(e.request)));
});
