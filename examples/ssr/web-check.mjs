// Server-side rendering in a real browser: builds and starts the `server` binary on a free port, serving the
// limonite-built client (target/js, after `limonite build`). Checks the HTML the server sends for /todos/7 has the page's
// content before any script runs, then opens it in headless Chrome, where the client hydrates it: the server's nodes
// stay (marked before the app's script runs, still there after), handlers work on them, and a link navigates in place. The page posts what it saw to a collector here.
import http from "node:http";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import readline from "node:readline";
import { spawn, spawnSync } from "node:child_process";
const here = import.meta.dirname;
const out = path.resolve(here, "target/js");
const CHROME = process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
if (!fs.existsSync(path.join(out, "ssr.js"))) { console.error("web: no target/js/ssr.js; run `node ../../../limonite/bin/limonite.mjs build` first"); process.exit(1); }
const built = spawnSync("cargo", ["build", "--no-default-features", "--features", "server", "--bin", "server"], { cwd: here, stdio: "inherit", env: { ...process.env, CARGO_TARGET_DIR: path.join(here, "target/server-build") } });
if (built.status !== 0) process.exit(1);

const page = (collector) => `
const w = (ms) => new Promise((r) => setTimeout(r, ms));
const until = async (f) => { for (let i = 0; i < 400 && !f(); i++) await w(25); };
const $ = (q) => document.querySelector(q);
const h2s = () => [...document.querySelectorAll("h2")].map((h) => h.textContent).join("|");
const comments = (d) => { const t = document.createTreeWalker(document.body, NodeFilter.SHOW_COMMENT); let n = 0; while (t.nextNode()) if (t.currentNode.data === d) n++; return n; };
// (this runs before the app's script: the page is the server's) mark the server's nodes
const server = [".app", "nav", "nav a", ".clicks", "main", "h2"].map($);
server.forEach((n) => (n.__server = true));
const log = [];
window.__marker = "same page";
await until(() => performance.getEntriesByType("resource").some((e) => e.name.endsWith("/ssr.js")) && comments("[") === 0);
await w(50);
log.push(h2s(), "apps: " + document.querySelectorAll(".app").length, "lazy chunk: " + performance.getEntriesByType("resource").some((e) => e.name.endsWith("/ssr.TodoPage.js")),
  "adopted: " + server.every((n) => n.__server && n.isConnected), "regions opened: " + comments("["));
$(".clicks").click(); $(".clicks").click();
await until(() => $(".clicks").textContent === "2 clicks");
log.push($(".clicks").textContent, "same button: " + server[3].isConnected);
[...document.querySelectorAll("a")].find((a) => a.textContent === "Todo 3").click();
await until(() => h2s() === "Todo 3");
log.push(h2s(), location.pathname, window.__marker);
await fetch(${JSON.stringify(collector)}, { method: "POST", mode: "no-cors", body: JSON.stringify(log) });
`;
// the second visit: a page that does not match (one server key taken away before the app runs) is an error, not a guess
const broken = (collector) => `
const w = (ms) => new Promise((r) => setTimeout(r, ms));
document.querySelector("main").removeAttribute("data-hk");
const errors = [];
addEventListener("error", (e) => errors.push(String(e.error?.message ?? e.message)));
addEventListener("unhandledrejection", (e) => errors.push(String(e.reason?.message ?? e.reason)));
for (let i = 0; i < 200 && !errors.length; i++) await w(25);
await fetch(${JSON.stringify(collector)}, { method: "POST", mode: "no-cors", body: JSON.stringify(errors) });
`;
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "lazuli-ssr-"));
for (const f of fs.readdirSync(out).filter((f) => f.endsWith(".js"))) fs.copyFileSync(path.join(out, f), path.join(tmp, f));

let chrome, server, results = [], waiting, consoleText = "";
const stop = () => { chrome?.kill(); server?.stdin.end(); server?.kill(); };
process.on("exit", stop);
const collector = http.createServer((q, r) => { let s = ""; q.on("data", (c) => (s += c)); q.on("end", () => { r.end(); waiting?.(JSON.parse(s)); }); });
await new Promise((r) => collector.listen(0, "127.0.0.1", r));
const collect = `http://127.0.0.1:${collector.address().port}/result`;
fs.writeFileSync(path.join(tmp, "check.js"), page(collect));
server = spawn(path.join(here, "target/server-build/debug/server"), ["--port", "0", "--assets", tmp, "--script", "/check.js"], { stdio: ["pipe", "pipe", "inherit"] });
const url = (await new Promise((r) => readline.createInterface({ input: server.stdout }).once("line", r))).replace("listening on ", "");
console.log("server at " + url);
/// opens `page` in a new headless Chrome; what its check posted
const visit = (page) => new Promise((resolve, reject) => {
  const timer = setTimeout(() => reject(new Error("no result: " + (consoleText.match(/CONSOLE[^\n]*/g) ?? []).slice(0, 4).join(" | "))), 30000);
  waiting = (v) => { clearTimeout(timer); resolve(v); };
  consoleText = "";
  chrome = spawn(CHROME, ["--headless=new", "--disable-gpu", "--no-first-run", "--enable-logging=stderr", "--user-data-dir=" + fs.mkdtempSync(path.join(tmp, "chrome-")), page]);
  chrome.stderr.on("data", (c) => (consoleText += c));
}).finally(async () => { chrome.kill(); if (chrome.exitCode === null && chrome.signalCode === null) await new Promise((r) => chrome.once("exit", r)); });
let served, result, errors;
try {
  served = await (await fetch(url + "/todos/7")).text();
  result = await visit(url + "/todos/7");
  fs.writeFileSync(path.join(tmp, "check.js"), broken(collect));
  errors = await visit(url + "/todos/7");
} finally { collector.close(); stop(); }
try { fs.rmSync(tmp, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 }); } catch {}
const before = served.includes("<h2>Todo <!--[-->7<!--]--></h2>") && served.includes("Todo 3<!--]--></a>");
console.log("  served HTML has the page: " + before);
const want = ["Todo 7", "apps: 1", "lazy chunk: true", "adopted: true", "regions opened: 0", "2 clicks", "same button: true", "Todo 3", "/todos/3", "same page"];
console.log(result.map((x) => "  " + x).join("\n"));
const refused = errors.some((e) => e.includes("hydration mismatch: the server rendered no <main> with key"));
console.log("  a page that does not match: " + (refused ? "refused" : "not refused: " + JSON.stringify(errors)));
const ok = before && refused && JSON.stringify(result) === JSON.stringify(want);
console.log(ok ? "web: the server's HTML has the page; the client adopts its nodes (hydrates), then updates and navigates in place" : "web: differs from " + JSON.stringify(want));
process.exit(ok ? 0 : 1);
