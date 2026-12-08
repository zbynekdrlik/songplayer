// #362: the files a share left in the service worker's cache (sw.js).
// sp-ui has no js-sys / wasm-bindgen-futures: `share_load(done)` reads them
// and calls `done(count)`; `share_file(i)` hands one over as a File, in the
// order shared; `share_clear()` empties the cache.
const SHARE_CACHE = "sp-share";
let loaded = [];

export function share_load(done) {
  (async () => {
    loaded = [];
    if ("caches" in self) {
      const cache = await caches.open(SHARE_CACHE);
      const keys = await cache.keys();
      keys.sort((a, b) => Number(a.url.split("/").pop()) - Number(b.url.split("/").pop()));
      for (const key of keys) {
        const resp = await cache.match(key);
        if (!resp) continue;
        const blob = await resp.blob();
        const name = decodeURIComponent(resp.headers.get("x-sp-name") || "subor");
        loaded.push(new File([blob], name, { type: blob.type }));
      }
    }
    done(loaded.length);
  })().catch(() => done(0));
}

export function share_file(i) {
  return loaded[i];
}

export function share_clear() {
  loaded = [];
  if ("caches" in self) caches.delete(SHARE_CACHE).catch(() => {});
}
