//! The app installed in the browser (lazuli's `enable_install`): a service worker (`sw.js`) that caches every file the
//! browser loads (the app's module, its chunks, wasm, the page), and a manifest (`lazuli.json`) of them with their
//! sizes (what the app can say installing costs) and the version they make up.
//!
//! The service worker, once the user asks for it (it is never registered otherwise):
//! * on install, fetches each file into a cache of this version, telling the page how far it is (`progress`), and
//!   the app's page without content (the server's answer to a request with `x-lazuli-shell: 1`; one with rendered
//!   content is refused, as the client would adopt the wrong page);
//! * on activate, deletes older versions' caches and takes over the open pages (`installed`);
//! * answers a navigation with that page, and a request for one of its files from the cache. For the page's data it
//!   asks the server (`x-lazuli-data: <version>`: a server answers with the data its render of that URL loads, as
//!   text, and the page's status; `x-lazuli-version` when it has a newer version, which the worker then installs) and
//!   puts it in the page, so the client renders at once with it. No network, no answer in 4 seconds, or a server
//!   that sends HTML: the page without data (the client loads it). Anything else (server functions, other origins)
//!   goes to the network as it would without it.
//! A new version installs beside the running one and waits; the app's update (`lazuli:update`) switches to it.
use std::path::Path;

/// 64-bit FNV-1a: the version, from the files' contents
fn fnv(h: &mut u64, b: &[u8]) { for x in b { *h ^= *x as u64; *h = h.wrapping_mul(0x100000001b3) } }

/// `installs`: whether the app can install (its code registers the service worker). An app that cannot gets a
/// worker that removes itself instead (`GONE`): a service worker belongs to the origin, so one another app left on
/// this host and port (an example served there before) would otherwise go on answering for this one.
pub fn write(public: &Path, installs: bool) -> Result<(), String> {
    if !installs {
        let _ = std::fs::remove_file(public.join("lazuli.json"));
        return std::fs::write(public.join("sw.js"), GONE).map_err(|e| e.to_string());
    }
    let mut files: Vec<(String, u64)> = vec![];
    let mut h: u64 = 0xcbf29ce484222325;
    let mut names: Vec<String> = std::fs::read_dir(public).map_err(|e| e.to_string())?.flatten().map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n != "sw.js" && n != "lazuli.json" && n != "index.html").collect();
    names.sort();
    for n in &names {
        let b = std::fs::read(public.join(n)).map_err(|e| format!("{n}: {e}"))?;
        fnv(&mut h, n.as_bytes());
        fnv(&mut h, &b);
        files.push((format!("/{n}"), b.len() as u64));
    }
    // (a static app's page is a file too: in the version, and fetched as the page)
    if let Ok(b) = std::fs::read(public.join("index.html")) { fnv(&mut h, &b) }
    let version = format!("{h:016x}");
    let total: u64 = files.iter().map(|f| f.1).sum();
    let list = files.iter().map(|(u, s)| format!("[{},{s}]", serde_json::to_string(u).unwrap())).collect::<Vec<_>>().join(",");
    std::fs::write(public.join("lazuli.json"), format!("{{\"version\":\"{version}\",\"bytes\":{total},\"files\":[{list}]}}\n")).map_err(|e| e.to_string())?;
    std::fs::write(public.join("sw.js"), SW.replace("__VERSION__", &version).replace("__FILES__", &list).replace("__TOTAL__", &total.to_string())).map_err(|e| e.to_string())?;
    Ok(())
}

/// The worker for an app that does not install: it deletes lazuli's caches, unregisters itself and reloads the open
/// pages, so they load from the server again
const GONE: &str = r#"// lazuli's service worker for an app that is not installed in the browser (lazuli-cli, src/install.rs): another
// app's worker was here (a service worker belongs to the origin); this one removes it, and itself
self.addEventListener("install", () => self.skipWaiting());
self.addEventListener("activate", (e) => e.waitUntil((async () => {
  for (const k of await caches.keys()) if (k.startsWith("lazuli-")) await caches.delete(k);
  await self.registration.unregister();
  for (const c of await self.clients.matchAll({ type: "window" })) c.navigate(c.url);
})()));
"#;

const SW: &str = r#"// lazuli's service worker (lazuli-cli, src/install.rs): the app installed in this browser
const VERSION = "__VERSION__", FILES = [__FILES__], TOTAL = __TOTAL__;
const CACHE = "lazuli-" + VERSION, PAGE = "/__lazuli_page";
const OWN = new Set(FILES.map((f) => f[0]));
const tell = async (m) => { for (const c of await self.clients.matchAll({ includeUncontrolled: true, type: "window" })) c.postMessage({ lazuli: m.kind, version: VERSION, ...m }); };
self.addEventListener("install", (e) => e.waitUntil((async () => {
  try {
    const cache = await caches.open(CACHE);
    let done = 0;
    await tell({ kind: "progress", done, total: TOTAL });
    for (const [url, size] of FILES) {
      const r = await fetch(url, { cache: "no-cache" });
      if (!r.ok) throw new Error(`cannot fetch ${url}: ${r.status}`);
      await cache.put(url, r);
      done += size;
      await tell({ kind: "progress", done, total: TOTAL });
    }
    // the app's page without content: what a navigation gets from now on
    const page = await fetch("/", { headers: { "x-lazuli-shell": "1" }, cache: "no-cache" });
    const text = await page.text();
    if (!page.ok) throw new Error(`cannot fetch the app's page: ${page.status}`);
    if (text.includes("data-hk=")) throw new Error("the server's page for x-lazuli-shell has rendered content (a server answers that header with its page, empty)");
    await cache.put(PAGE, new Response(text, { headers: { "content-type": "text/html; charset=utf-8" } }));
  } catch (err) {
    await caches.delete(CACHE);
    await tell({ kind: "failed", message: String(err.message ?? err) });
    throw err;
  }
})()));
self.addEventListener("activate", (e) => e.waitUntil((async () => {
  for (const k of await caches.keys()) if (k.startsWith("lazuli-") && k !== CACHE) await caches.delete(k);
  await self.clients.claim();
  await tell({ kind: "installed" });
})()));
self.addEventListener("message", (e) => { if (e.data === "lazuli:update") self.skipWaiting(); });
// a navigation: the app's page, with the server's data for this URL in it when the server has it
const navigate = async (r) => {
  const page = await (await caches.open(CACHE)).match(PAGE);
  if (!page) return fetch(r);
  let html = await page.text(), status = 200;
  try {
    const stop = new AbortController(), timer = setTimeout(() => stop.abort(), 4000);
    const d = await fetch(r.url, { headers: { "x-lazuli-data": VERSION }, signal: stop.signal, cache: "no-store", credentials: "same-origin" });
    clearTimeout(timer);
    if ((d.headers.get("content-type") ?? "").startsWith("text/plain")) {
      status = d.status;
      const data = await d.text();
      if (data) html = html.replace(/<div id=["']?app["']?[^>]*>/, (open) => open + '<script type="text/plain" id="lazuli-data">' + data + "</script>");
      const v = d.headers.get("x-lazuli-version");
      if (v && v !== VERSION) self.registration.update();
    }
  } catch {}
  return new Response(html, { status, headers: { "content-type": "text/html; charset=utf-8" } });
};
self.addEventListener("fetch", (e) => {
  const r = e.request, url = new URL(r.url);
  if (r.method !== "GET" || url.origin !== location.origin) return;
  if (r.mode === "navigate") { e.respondWith(navigate(r)); return; }
  if (OWN.has(url.pathname)) e.respondWith(caches.open(CACHE).then((c) => c.match(url.pathname)).then((m) => m ?? fetch(r)));
});
"#;
