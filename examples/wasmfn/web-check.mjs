// The wasmfn app in a real browser: serves target/js (after `limonite build`: wasmfn.js, rt.js, limonite-wasm.js, wasmfn.wasm),
// opens it in headless Chrome, and has the page click the button three times, waiting each time for the result the
// #[wasm] functions give. Expects the same texts as tests/native.rs sees in Blitz, and checks that the module was
// fetched only once, on the first click (not when the page loaded).
import http from "node:http";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawn } from "node:child_process";
const out = path.resolve(import.meta.dirname, "target/js");
const CHROME = process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const page = `
const w = (ms) => new Promise((r) => setTimeout(r, ms));
for (let i = 0; i < 100 && !document.querySelector("button"); i++) await w(30);
const text = () => document.querySelector(".result")?.textContent ?? "(nothing mounted)";
const fetched = () => performance.getEntriesByType("resource").filter((e) => e.name.endsWith(".wasm")).length;
const log = [text(), "wasm fetched before the first click: " + fetched()];
for (let i = 0; i < 3; i++) {
  const before = text();
  document.querySelector("button").click();
  for (let k = 0; k < 200 && text() === before; k++) await w(10);
  log.push(text());
}
log.push("wasm fetched: " + fetched());
await fetch("/result", { method: "POST", body: JSON.stringify(log) });
`;
const types = { ".js": "text/javascript", ".wasm": "application/wasm" };
const result = await new Promise((resolve, reject) => {
  let chrome, err = "", timer;
  const srv = http.createServer((q, r) => {
    if (q.url === "/result") { let s = ""; q.on("data", (c) => (s += c)); q.on("end", () => { r.end(); chrome.kill(); srv.close(); clearTimeout(timer); resolve(JSON.parse(s)); }); return; }
    if (q.url === "/") { r.setHeader("content-type", "text/html; charset=utf-8"); r.end(`<!doctype html><meta charset=utf-8><body><div id=app></div><script type=module src=/wasmfn.js></script><script type=module>${page}</script>`); return; }
    const f = path.join(out, path.basename(q.url)), type = types[path.extname(f)];
    if (type && fs.existsSync(f)) { r.setHeader("content-type", type); r.end(fs.readFileSync(f)); return; }
    r.statusCode = 404; r.end();
  });
  srv.listen(0, "127.0.0.1", () => {
    chrome = spawn(CHROME, ["--headless=new", "--disable-gpu", "--no-first-run", "--enable-logging=stderr", "--user-data-dir=" + fs.mkdtempSync(path.join(os.tmpdir(), "lazuli-wasmfn-")), `http://127.0.0.1:${srv.address().port}/`]);
    chrome.stderr.on("data", (c) => (err += c));
    timer = setTimeout(() => { chrome.kill(); srv.close(); reject(new Error("no result: " + (err.match(/CONSOLE[^\n]*/g) ?? []).slice(0, 4).join(" | "))); }, 25000);
  });
});
const want = ["not counted yet", "wasm fetched before the first click: 0", "8 words, adler32 fc0e12c0", "16 words, adler32 c733257f", "24 words, adler32 6160383e", "wasm fetched: 1"];
console.log(result.map((x) => "  " + x).join("\n"));
const ok = JSON.stringify(result) === JSON.stringify(want);
console.log(ok ? "web: the #[wasm] functions give what they give in Blitz" : "web: differs from " + JSON.stringify(want));
process.exit(ok ? 0 : 1);
