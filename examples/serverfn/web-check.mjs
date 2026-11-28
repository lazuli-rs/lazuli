// Server functions in a real browser: builds and starts the axum `server` binary on a free port, serving the
// limonite-built client (target/js, after `limonite build`) from itself, so the page's origin is the API's; opens it in
// headless Chrome, where the page adds a todo, triggers an error and shows one todo, then posts what it showed to a
// collector here (another port). Expects the same texts as tests/native.rs sees in Blitz.
import http from "node:http";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import readline from "node:readline";
import { spawn, spawnSync } from "node:child_process";
const here = import.meta.dirname;
const out = path.resolve(here, "target/js");
const CHROME = process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
if (!fs.existsSync(path.join(out, "serverfn.js"))) { console.error("web: no target/js/serverfn.js; run `node ../../../limonite/bin/limonite.mjs build` first"); process.exit(1); }
const built = spawnSync("cargo", ["build", "--no-default-features", "--features", "server", "--bin", "server"], { cwd: here, stdio: "inherit", env: { ...process.env, CARGO_TARGET_DIR: path.join(here, "target/server-build") } });
if (built.status !== 0) process.exit(1);

// the page's script, and the page itself, next to the client's files in a folder the server serves
const page = (collector) => `
const w = (ms) => new Promise((r) => setTimeout(r, ms));
const $ = (s) => document.querySelector(s);
const text = (s) => $(s)?.textContent ?? "(none)";
const until = async (f) => { for (let i = 0; i < 400 && !f(); i++) await w(25); };
const items = () => [...document.querySelectorAll(".todos li")].map((l) => l.textContent).join("|");
const log = [];
await until(() => $(".status") && text(".status") !== "loading");
log.push(text(".status"), items());
const input = $(".new");
input.value = "Walk dog"; input.dispatchEvent(new Event("input", { bubbles: true })); await w(10);
$(".add").click(); await until(() => text(".status") === "3 todos");
log.push(text(".status"), items(), text(".detail"));
$(".add").click(); await until(() => text(".detail").startsWith("error"));
log.push(text(".detail"));
$(".first").click(); await until(() => text(".detail").startsWith("#"));
log.push(text(".detail"), "same origin: " + (performance.getEntriesByType("resource").filter((e) => e.name.includes("/api/")).every((e) => e.name.startsWith(location.origin + "/api/"))));
await fetch(${JSON.stringify(collector)}, { method: "POST", mode: "no-cors", body: JSON.stringify(log) });
`;
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "lazuli-serverfn-"));
for (const f of ["serverfn.js", "rt.js"]) fs.copyFileSync(path.join(out, f), path.join(tmp, f));
fs.writeFileSync(path.join(tmp, "index.html"), `<!doctype html><meta charset=utf-8><body><div id=app></div><script type=module src=/serverfn.js></script><script type=module src=/check.js></script>`);

let chrome, server;
const stop = () => { chrome?.kill(); server?.stdin.end(); server?.kill(); };
process.on("exit", stop);
const result = await new Promise((resolve, reject) => {
  let err = "", timer;
  const collector = http.createServer((q, r) => {
    let s = ""; q.on("data", (c) => (s += c)); q.on("end", () => { r.end(); collector.close(); clearTimeout(timer); resolve(JSON.parse(s)); });
  });
  collector.listen(0, "127.0.0.1", () => {
    fs.writeFileSync(path.join(tmp, "check.js"), page(`http://127.0.0.1:${collector.address().port}/result`));
    server = spawn(path.join(here, "target/server-build/debug/server"), ["--port", "0", "--assets", tmp, "--until-stdin-closes"], { stdio: ["pipe", "pipe", "inherit"] });
    readline.createInterface({ input: server.stdout }).once("line", (line) => {
      const url = line.replace("listening on ", "");
      console.log("server at " + url);
      chrome = spawn(CHROME, ["--headless=new", "--disable-gpu", "--no-first-run", "--enable-logging=stderr", "--user-data-dir=" + path.join(tmp, "chrome"), url + "/"]);
      chrome.stderr.on("data", (c) => (err += c));
    });
    timer = setTimeout(() => { collector.close(); reject(new Error("no result: " + (err.match(/CONSOLE[^\n]*/g) ?? []).slice(0, 4).join(" | "))); }, 30000);
  });
}).finally(stop);
// (Chrome may still be writing its profile as it exits: wait for it, then retry)
if (chrome && chrome.exitCode === null && chrome.signalCode === null) await new Promise((r) => chrome.once("exit", r));
try { fs.rmSync(tmp, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 }); } catch {}
const want = ["2 todos", "Buy milk|Write docs (done)", "3 todos", "Buy milk|Write docs (done)|Walk dog", "added #3", "error 400: a todo needs a title", "#1 Buy milk", "same origin: true"];
console.log(result.map((x) => "  " + x).join("\n"));
const ok = JSON.stringify(result) === JSON.stringify(want);
console.log(ok ? "web: server functions behave as in Blitz, from the API's own origin" : "web: differs from " + JSON.stringify(want));
process.exit(ok ? 0 : 1);
