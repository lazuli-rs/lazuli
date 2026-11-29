// Data in a real browser: /todos/2 typed. The server renders it with its todo (a server function's result); the
// client hydrates it with that data: it adopts the server's nodes and does not ask the server function again. A link
// to /todos/3 loads that todo through the server function; the list loads on its page; back on /todos/2, the data the
// page carried is used again (no request). The home page's form adds a todo through an action: the form is busy
// until it is done, and the list loads again with it. Then the app is installed (its service worker), and /todos/3 and /todos/9
// typed: the worker asks the server for the page's data only and puts it in the app's page, so the client renders
// at once with it (no server function request, no rendered page from the server). Builds with lazuli-cli; serves target/lazuli/public through the app's
// server; the page's check posts what it saw to a collector here.
import http from "node:http";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import readline from "node:readline";
import { spawn, spawnSync } from "node:child_process";
const here = import.meta.dirname;
const CHROME = process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const built = spawnSync(path.join(here, "../../cli/target/debug/lazuli"), ["build"], { cwd: here, stdio: ["ignore", "ignore", "inherit"] });
if (built.status !== 0) { console.error("web: lazuli build failed"); process.exit(1); }
const check = (collector) => `
const w = (ms) => new Promise((r) => setTimeout(r, ms));
const until = async (f, n = 400) => { for (let i = 0; i < n && !f(); i++) await w(25); return f(); };
const $ = (q) => document.querySelector(q);
// (before the app's script runs: the server's heading, to see it is adopted)
const serverTitle = $("h2.title");
if (serverTitle) serverTitle.__server = true;
const asked = (p) => performance.getEntriesByType("resource").filter((e) => new URL(e.name).pathname === p).length;
const link = (t) => [...document.querySelectorAll("a")].find((a) => a.textContent === t);
const log = JSON.parse(sessionStorage.getItem("log") ?? "[]");
const step = sessionStorage.getItem("step") ?? "1";
const stats = async () => (await fetch("/__stats")).text();
const save = (next, to) => { sessionStorage.setItem("log", JSON.stringify(log)); sessionStorage.setItem("step", next); location.href = to; };
await until(() => performance.getEntriesByType("resource").some((e) => e.name.endsWith("/data.js")) && !$("#lazuli-data"));
await w(150);
if (step === "1") {
log.push("typed /todos/2: " + $("h2.title").textContent + ", adopted " + ($("h2.title") === serverTitle && serverTitle.__server) + ", asked /api/todos/2 " + asked("/api/todos/2"));
link("Three").click();
await until(() => $("h2.title")?.textContent === "Walk the dog");
log.push("link /todos/3: " + $("h2.title").textContent + ", asked /api/todos/3 " + asked("/api/todos/3"));
link("Todos").click();
await until(() => $(".state")?.textContent === "3 todos");
log.push("link /: " + $(".state").textContent + ", " + [...document.querySelectorAll("li")].map((l) => l.textContent).join(" | ") + ", asked /api/todos " + asked("/api/todos"));
link("Two").click();
await until(() => $("h2.title")?.textContent.startsWith("Write"));
await w(100);
log.push("link /todos/2: " + $("h2.title").textContent + ", asked /api/todos/2 " + asked("/api/todos/2"));
// an action: the form adds a todo, and the list loads again (every query revalidates after it)
link("Todos").click();
await until(() => $(".state")?.textContent === "3 todos");
$("form.add input").value = "Feed the cat";
$("form.add").requestSubmit();
const busy = $("form.add").getAttribute("aria-busy");
await until(() => $(".state")?.textContent === "4 todos" && $(".added")?.textContent !== "");
log.push("action add: busy " + busy + ", " + $(".state").textContent + ", last " + [...document.querySelectorAll("li")].at(-1).textContent + ", " + $(".added").textContent + ", busy after " + $("form.add").getAttribute("aria-busy"));
// a page whose data's server function redirects: the app goes where it says, in the app
link("Secret").click();
await until(() => asked("/api/secret") > 0 && location.pathname === "/" && $(".state")?.textContent === "4 todos");
await w(100);
log.push("link /secret: redirected to " + location.pathname + ", " + $(".state").textContent);
// a form posted as a browser without a script posts it: the server answers with a redirect back and a flash cookie
await fetch("/api/todos", { method: "POST", headers: { "content-type": "application/x-www-form-urlencoded" }, body: "title=Plant+a+tree", redirect: "manual" });
save("flash", "/");
} else if (step === "flash") {
  // the page the server rendered shows the outcome, and the client hydrates it with the same
  await until(() => $(".added")?.textContent.startsWith("added"));
  log.push("no-JS post, then /: " + $(".added").textContent + ", " + $(".state").textContent + ", adopted " + ($(".added").closest("[data-hk]") !== null || !!document.querySelector("[data-hk]")));
  // installed: the service worker caches the app
  await navigator.serviceWorker.register("/sw.js");
  log.push("installed " + await until(() => !!navigator.serviceWorker.controller, 800));
  save("2", "/todos/3");
} else if (step === "2") {
  await until(() => $("h2.title")?.textContent === "Walk the dog");
  log.push("installed, typed /todos/3: " + $("h2.title").textContent + ", rendered here " + !document.querySelector("[data-hk]") + ", asked /api/todos/3 " + asked("/api/todos/3") + ", " + await stats());
  save("3", "/todos/9");
} else {
  await until(() => $("h2.title")?.textContent.startsWith("error"));
  log.push("installed, typed /todos/9: " + $("h2.title").textContent + ", asked /api/todos/9 " + asked("/api/todos/9") + ", " + await stats());
await fetch(${JSON.stringify(collector)}, { method: "POST", mode: "no-cors", body: JSON.stringify(log) });
}
`;
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "lazuli-data-"));
fs.cpSync(path.join(here, "target/lazuli/public"), path.join(tmp, "public"), { recursive: true });
let chrome, server, consoleText = "";
const stop = () => { chrome?.kill(); server?.stdin.end(); server?.kill(); };
process.on("exit", stop);
let result;
try {
  result = await new Promise((resolve, reject) => {
    const collector = http.createServer((q, r) => { let s = ""; q.on("data", (c) => (s += c)); q.on("end", () => { r.end(); collector.close(); resolve(JSON.parse(s)); }); });
    collector.listen(0, "127.0.0.1", () => {
      fs.writeFileSync(path.join(tmp, "public/check.js"), check(`http://127.0.0.1:${collector.address().port}/`));
      server = spawn(path.join(here, "target/lazuli/server-build/debug/server"), ["--port", "0", "--assets", path.join(tmp, "public"), "--script", "/check.js"], { stdio: ["pipe", "pipe", "inherit"] });
      readline.createInterface({ input: server.stdout }).once("line", (line) => {
        const url = line.replace("listening on ", "");
        chrome = spawn(CHROME, ["--headless=new", "--disable-gpu", "--no-first-run", "--enable-logging=stderr", "--user-data-dir=" + path.join(tmp, "chrome"), url + "/todos/2"]);
        chrome.stderr.on("data", (c) => (consoleText += c));
      });
      setTimeout(() => { collector.close(); reject(new Error("no result: " + (consoleText.match(/CONSOLE[^\n]*/g) ?? []).slice(0, 6).join(" | "))); }, 45000);
    });
  });
} finally { stop(); }
if (chrome && chrome.exitCode === null && chrome.signalCode === null) await new Promise((r) => chrome.once("exit", r));
try { fs.rmSync(tmp, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 }); } catch {}
const want = [
  "typed /todos/2: Write <docs> & tests, adopted true, asked /api/todos/2 0",
  "link /todos/3: Walk the dog, asked /api/todos/3 1",
  "link /: 3 todos, Buy milk | Write <docs> & tests | Walk the dog, asked /api/todos 1",
  "link /todos/2: Write <docs> & tests, asked /api/todos/2 0",
  "action add: busy true, 4 todos, last Feed the cat, added #4, busy after null",
  "link /secret: redirected to /, 4 todos",
  "no-JS post, then /: added #5, 5 todos, adopted true",
  "installed true",
  "installed, typed /todos/3: Walk the dog, rendered here true, asked /api/todos/3 0, pages 2 data 1",
  "installed, typed /todos/9: error: error running server function: no todo #9, asked /api/todos/9 0, pages 2 data 2",
];
console.log(result.map((x) => "  " + x).join("\n"));
const ok = JSON.stringify(result) === JSON.stringify(want);
console.log(ok ? "web: pages come with their data; the client hydrates with it and loads only what links need; installed, a typed URL gets only its data" : "web: differs from\n" + want.map((x) => "  " + x).join("\n"));
process.exit(ok ? 0 : 1);
