// node harness/speed.mjs <dir holding name.js and rt.js> <counter|todomvc> [rounds]: headless Chrome, median ms
import http from "node:http";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawn } from "node:child_process";
const [dir, name, roundsArg] = process.argv.slice(2);
const rounds = +(roundsArg ?? 5);
const CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const pages = {
  counter: `
const w = (ms) => new Promise((r) => setTimeout(r, ms));
for (let i = 0; i < 100 && !document.querySelector("button"); i++) await w(30);
const b = document.querySelector("button");
const text = () => document.querySelector("#app > div")?.textContent;
const res = [];
for (let r = 0; r < ${rounds}; r++) {
  const t0 = performance.now();
  for (let i = 0; i < 10000; i++) { b.click(); await null; }
  await w(0);
  res.push(performance.now() - t0);
}
res.push(text());
await fetch("/result", { method: "POST", body: JSON.stringify(res) });`,
  todomvc: `
const w = (ms) => new Promise((r) => setTimeout(r, ms));
for (let i = 0; i < 100 && !document.querySelector(".new-todo"); i++) await w(30);
const $ = (s) => [...document.querySelectorAll(s)];
const input = document.querySelector(".new-todo");
const res = [];
for (let r = 0; r < ${rounds}; r++) {
  const t0 = performance.now();
  for (let i = 0; i < 200; i++) {
    input.value = "todo " + i; input.dispatchEvent(new Event("input", { bubbles: true })); await null;
    input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })); await null;
  }
  for (const t of $(".toggle")) { t.click(); await null; }
  for (const t of $(".toggle")) { t.click(); await null; }
  for (const d of $(".destroy")) { d.click(); await null; }
  await w(0);
  res.push(performance.now() - t0);
}
res.push(document.querySelector(".todo-list")?.children.length ?? "no list");
await fetch("/result", { method: "POST", body: JSON.stringify(res) });`,
};
const result = await new Promise((resolve, reject) => {
  let chrome, err = "", timer;
  const srv = http.createServer((q, r) => {
    if (q.url === "/result") { let s = ""; q.on("data", (c) => (s += c)); q.on("end", () => { r.end(); chrome.kill(); srv.close(); clearTimeout(timer); resolve(JSON.parse(s)); }); return; }
    if (q.url === "/") { r.setHeader("content-type", "text/html; charset=utf-8"); r.end(`<!doctype html><meta charset=utf-8><body><div id=app></div><script type=module src=/${name}.js></script><script type=module>${pages[name]}</script>`); return; }
    const f = path.join(dir, path.basename(q.url));
    if (q.url.endsWith(".js") && fs.existsSync(f)) { r.setHeader("content-type", "text/javascript"); r.end(fs.readFileSync(f)); return; }
    r.statusCode = 404; r.end();
  });
  srv.listen(0, "127.0.0.1", () => {
    chrome = spawn(CHROME, ["--headless=new", "--disable-gpu", "--no-first-run", "--enable-logging=stderr", "--user-data-dir=" + fs.mkdtempSync(path.join(os.tmpdir(), "lazuli-bench-")), `http://127.0.0.1:${srv.address().port}/`]);
    chrome.stderr.on("data", (c) => (err += c));
    timer = setTimeout(() => { chrome.kill(); srv.close(); reject(new Error("no result: " + (err.match(/CONSOLE[^\n]*/g) ?? []).slice(0, 4).join(" | "))); }, 100000);
  });
});
const last = result.pop();
const ms = result.map((x) => Math.round(x));
console.log(name, path.basename(dir), "ms per round:", ms.join(" "), "best", Math.min(...ms), "median", ms.slice().sort((a, b) => a - b)[ms.length >> 1], "end:", last);
