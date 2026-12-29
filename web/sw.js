// Keeps the app itself available without a connection, so it can say that the
// server is off. Never stores anything from /api/.
const NAME = "shell-13";
const SHELL = ["/", "/app.js", "/text.js", "/dates.js", "/viewer.js", "/markdown.js", "/pad.js", "/camera.js", "/style.css", "/icon.svg", "/manifest.webmanifest", "/art/garden-wide.webp"];

self.addEventListener("install", (e) => {
  e.waitUntil(caches.open(NAME).then((c) => c.addAll(SHELL)).then(() => self.skipWaiting()));
});
self.addEventListener("activate", (e) => {
  e.waitUntil(
    caches.keys()
      .then((keys) => Promise.all(keys.filter((k) => k !== NAME).map((k) => caches.delete(k))))
      .then(() => self.clients.claim()),
  );
});
self.addEventListener("fetch", (e) => {
  const url = new URL(e.request.url);
  if (e.request.method !== "GET" || url.origin !== location.origin || !SHELL.includes(url.pathname)) return;
  e.respondWith(
    fetch(e.request)
      .then((answer) => {
        if (answer.ok) {
          const copy = answer.clone();
          e.waitUntil(caches.open(NAME).then((c) => c.put(url.pathname, copy)));
        }
        return answer;
      })
      .catch(() => caches.match(url.pathname)),
  );
});
