// #362: Android "Zdieľať → SongPlayer" (Web Share Target). The share is a
// POST of the whole file; a server would take it in ONE body and Cloudflare
// caps a body at 100 MB. So this worker keeps the shared files in the Cache
// Storage `sp-share` and sends the page to /prezentacie?share=1, which uploads
// them in the dashboard's own 8 MiB parts (share_inbox.js). Every other
// request passes through untouched: no offline cache.
const SHARE_CACHE = "sp-share";

self.addEventListener("install", () => self.skipWaiting());
self.addEventListener("activate", (event) => event.waitUntil(self.clients.claim()));

self.addEventListener("fetch", (event) => {
  const url = new URL(event.request.url);
  if (event.request.method !== "POST" || url.pathname !== "/share-target") return;
  event.respondWith(keepShare(event.request));
});

async function keepShare(request) {
  const form = await request.formData();
  const files = form.getAll("files").filter((f) => f instanceof File);
  const cache = await caches.open(SHARE_CACHE);
  for (const old of await cache.keys()) await cache.delete(old);
  let n = 0;
  for (const file of files) {
    const headers = {
      "content-type": file.type || "application/octet-stream",
      "x-sp-name": encodeURIComponent(file.name),
    };
    await cache.put(`/share-inbox/${n}`, new Response(file, { headers }));
    n += 1;
  }
  return Response.redirect("/prezentacie?share=1", 303);
}
