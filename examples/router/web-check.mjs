// Routing in a real browser: links (pushState), a parameter, not found, history.back() (popstate), and a deep link
// (the page loaded at /todos/7: the server answers every path with the page, as an app's server would). The todo
// page and About are lazy routes: their chunks load only when first shown (checked from the page's requests).
import http from "node:http";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawn } from "node:child_process";
const out = path.resolve(import.meta.dirname, "target/js");
const CHROME = process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const steps = `
const w = (ms) => new Promise((r) => setTimeout(r, ms));
for (let i = 0; i < 100 && !document.querySelector("h2"); i++) await w(30);
const h = () => document.querySelector("h2")?.textContent ?? "(no heading)";
const at = () => h() + " @ " + location.pathname;
const link = (t) => [...document.querySelectorAll("a")].find((a) => a.textContent === t);
// the chunks the page has loaded so far (the files beside router.js)
const chunks = () => "chunks: " + (performance.getEntriesByType("resource").map((e) => new URL(e.name).pathname.slice(1)).filter((f) => f.startsWith("router.") && f !== "router.js").sort().join(" ") || "none");
// (a lazy route shows its page once its chunk is there: wait for the heading to change)
// (the path changes before a lazy page's chunk is there: wait for a heading too)
const next = async () => { const was = at(); for (let i = 0; i < 200 && (at() === was || h() === "(no heading)"); i++) await w(20); await w(20); };
const log = [at(), chunks()];
if (location.pathname === "/") {
  for (const t of ["Todo 3", "Todo 7", "About", "Broken"]) { link(t).click(); await next(); log.push(at()); }
  log.push(chunks());
  for (let i = 0; i < 4; i++) { history.back(); await next(); log.push(at()); }
}
await fetch("/result", { method: "POST", body: JSON.stringify(log) });
`;
const visit = (start) => new Promise((resolve, reject) => {
  let chrome, err = "", timer;
  const srv = http.createServer((q, r) => {
    if (q.url === "/result") { let s = ""; q.on("data", (c) => (s += c)); q.on("end", () => { r.end(); chrome.kill(); srv.close(); clearTimeout(timer); resolve(JSON.parse(s)); }); return; }
    const f = path.join(out, path.basename(q.url));
    if (q.url.endsWith(".js") && fs.existsSync(f)) { r.setHeader("content-type", "text/javascript"); r.end(fs.readFileSync(f)); return; }
    // any other path is the page (the app routes it)
    r.setHeader("content-type", "text/html; charset=utf-8");
    r.end(`<!doctype html><meta charset=utf-8><body><div id=app></div><script type=module src=/router.js></script><script type=module>${steps}</script>`);
  });
  srv.listen(0, "127.0.0.1", () => {
    chrome = spawn(CHROME, ["--headless=new", "--disable-gpu", "--no-first-run", "--user-data-dir=" + fs.mkdtempSync(path.join(os.tmpdir(), "lazuli-router-")), `http://127.0.0.1:${srv.address().port}${start}`]);
    chrome.stderr.on("data", (c) => (err += c));
    timer = setTimeout(() => { chrome.kill(); srv.close(); reject(new Error("no result: " + (err.match(/CONSOLE[^\n]*/g) ?? []).slice(0, 4).join(" | "))); }, 25000);
  });
});
const a = await visit("/"), b = await visit("/todos/7");
const got = [...a, "deep link: " + b[0], "deep link " + b[1]];
const want = ["Home @ /", "chunks: none", "Todo 3 @ /todos/3", "Todo 7 @ /todos/7", "About @ /about", "Not found: /nowhere @ /nowhere",
  "chunks: router.About.js router.TodoPage.js",
  "About @ /about", "Todo 7 @ /todos/7", "Todo 3 @ /todos/3", "Home @ /", "deep link: Todo 7 @ /todos/7", "deep link chunks: router.TodoPage.js"];
console.log(got.map((x) => "  " + x).join("\n"));
const ok = JSON.stringify(got) === JSON.stringify(want);
console.log(ok ? "web: routing behaves as in Blitz (and deep links work)" : "web: differs from " + JSON.stringify(want));
process.exit(ok ? 0 : 1);
