// Components and control flow in a real browser: serves target/js (after `limonite build`), opens it in headless Chrome, and has the page
// click the button three times and post what it showed. Expects the same texts as tests/native.rs sees in Blitz.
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
const text = () => document.querySelector("#app > div")?.textContent ?? "(nothing mounted)";
const [inc, rev] = document.querySelectorAll("button");
const log = [text()];
inc.click(); await w(20); log.push(text());
inc.click(); await w(20); log.push(text());
rev.click(); await w(20); log.push(text());
log.push([...document.querySelectorAll("li")].map((l) => l.textContent).join(","));
const field = document.querySelector("input");
for (const s of ["A", "Ad", "Ada"]) { field.value = s; field.dispatchEvent(new Event("input", { bubbles: true })); await w(10); }
log.push(document.querySelector("#greet").textContent);
await fetch("/result", { method: "POST", body: JSON.stringify(log) });
`;
const result = await new Promise((resolve, reject) => {
  let chrome, err = "", timer;
  const srv = http.createServer((q, r) => {
    if (q.url === "/result") { let s = ""; q.on("data", (c) => (s += c)); q.on("end", () => { r.end(); chrome.kill(); srv.close(); clearTimeout(timer); resolve(JSON.parse(s)); }); return; }
    if (q.url === "/") { r.setHeader("content-type", "text/html; charset=utf-8"); r.end(`<!doctype html><meta charset=utf-8><body><div id=app></div><script type=module src=/flow.js></script><script type=module>${page}</script>`); return; }
    const f = path.join(out, path.basename(q.url));
    if (q.url.endsWith(".js") && fs.existsSync(f)) { r.setHeader("content-type", "text/javascript"); r.end(fs.readFileSync(f)); return; }
    r.statusCode = 404; r.end();
  });
  srv.listen(0, "127.0.0.1", () => {
    chrome = spawn(CHROME, ["--headless=new", "--disable-gpu", "--no-first-run", "--enable-logging=stderr", "--user-data-dir=" + fs.mkdtempSync(path.join(os.tmpdir(), "lazuli-flow-")), `http://127.0.0.1:${srv.address().port}/`]);
    chrome.stderr.on("data", (c) => (err += c));
    timer = setTimeout(() => { chrome.kill(); srv.close(); reject(new Error("no result: " + (err.match(/CONSOLE[^\n]*/g) ?? []).slice(0, 4).join(" | "))); }, 25000);
  });
});
const want = ["+rlow123tag:childhello ", "+rlow123tag:childhello ", "+rhigh123tag:childhello ", "+rhigh3214tag:childhello ", "3,2,1,4", "hello Ada"];
console.log(result.map((x) => "  " + x).join("\n"));
const ok = JSON.stringify(result) === JSON.stringify(want);
console.log(ok ? "web: Show, For, components and input behave as in Blitz" : "web: differs from " + JSON.stringify(want));
process.exit(ok ? 0 : 1);
