// Installing in a real browser (one profile throughout, so what it installs stays):
//   1. /editor typed: the server renders the layout and the editor's prompt; the editor's chunk is not fetched
//   2. Install: the status goes to installed, and the editor takes the prompt's place (its chunk from the cache)
//   3. / typed: answered by the service worker with the app's page, rendered by the client (no server render);
//      the home page's gated widget shows the chart
//   4. /sync typed: the layout and the native-only page's prompt, still without the server
// And a page only handhelds have: its code in no file, no link to it, and its URL a 404 with the not-found page.
// And /devices, gated on Bluetooth (only the browser knows): the server sends the fallback, the client adopts it, then
// shows what this browser supports (its chunk fetched only if that is the page).
// Builds with lazuli-cli (`lazuli build`), serves target/lazuli/public through the app's server. The page's check
// script posts what each step saw to a collector here.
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
const pub = path.join(here, "target/lazuli/public");
// where the code went: each gated part in its own chunk, the native-only one nowhere
const where = (m) => fs.readdirSync(pub).filter((f) => f.endsWith(".js") && fs.readFileSync(path.join(pub, f), "utf8").includes(m)).join(" ") || "nowhere";
const files = ["MARKER_CHART", "MARKER_EDITOR", "MARKER_NATIVE_ONLY", "MARKER_SCANNER"].map((m) => `${m}: ${where(m)}`);

const check = (collector) => `
const w = (ms) => new Promise((r) => setTimeout(r, ms));
const until = async (f, n = 400) => { for (let i = 0; i < n && !f(); i++) await w(25); return f(); };
const $ = (q) => document.querySelector(q);
const h2 = () => $(".content h2")?.textContent ?? "(none)";
const layout = () => !!($("nav") && $(".sidebar") && $("header .status"));
const renders = async () => (await fetch("/__renders")).text();
const fetched = (f) => performance.getEntriesByType("resource").some((e) => e.name.endsWith("/" + f));
const log = JSON.parse(sessionStorage.getItem("log") ?? "[]");
const step = sessionStorage.getItem("step") ?? (location.pathname === "/devices" ? "devices" : "1");
// (before the app's script runs: the server's nodes, to see they are adopted)
const serverNav = document.querySelector("nav");
if (serverNav) serverNav.__server = true;
await until(() => performance.getEntriesByType("resource").some((e) => e.name.endsWith("/install.js")) && $(".content h2"));
await w(100);
const server = !!document.querySelector("[data-hk]") ? "server-rendered" : "rendered here";
if (step === "1") {
  log.push("1 " + location.pathname + ": " + server + ", layout " + layout() + ", " + $(".status").textContent + ", " + h2() + ", editor chunk fetched " + fetched("install.Editor.js") + ", scanner link " + !!$('a[href="/scanner"]'));
  $(".install-now").click();
  const ok = await until(() => $(".status").textContent === "installed", 800);
  await until(() => h2() === "Editor");
  log.push("2 installed " + ok + ": " + h2() + ", editor chunk fetched " + fetched("install.Editor.js") + ", server renders " + await renders());
  sessionStorage.setItem("log", JSON.stringify(log)); sessionStorage.setItem("step", "3");
  location.href = "/";
} else if (step === "3") {
  await until(() => $(".chart:not(.locked)"));
  log.push("3 " + location.pathname + ": " + server + ", controlled " + !!navigator.serviceWorker.controller + ", " + $(".status").textContent + ", " + h2() + ", chart " + ($(".chart")?.textContent.startsWith("MARKER_CHART") ?? false) + ", os known " + !$(".os").textContent.includes("unknown") + ", server renders " + await renders());
  sessionStorage.setItem("log", JSON.stringify(log)); sessionStorage.setItem("step", "4");
  location.href = "/sync";
} else if (step === "devices") {
  // hydrating adopts the server's fallback; then this browser's answer takes over
  const bluetooth = "bluetooth" in navigator;
  await until(() => h2() === (bluetooth ? "Devices" : "No Bluetooth here"));
  log.push("devices: layout adopted " + (serverNav?.__server === true && serverNav.isConnected) + ", shows " + (h2() === (bluetooth ? "Devices" : "No Bluetooth here") ? "what this browser supports" : h2()) + ", devices chunk fetched " + (fetched("install.Devices.js") === bluetooth));
  await fetch(${JSON.stringify(collector)}, { method: "POST", mode: "no-cors", body: JSON.stringify(log) });
} else {
  log.push("4 " + location.pathname + ": " + server + ", layout " + layout() + ", " + h2() + ", server renders " + await renders());
  await fetch(${JSON.stringify(collector)}, { method: "POST", mode: "no-cors", body: JSON.stringify(log) });
}
`;
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "lazuli-install-"));
fs.cpSync(pub, path.join(tmp, "public"), { recursive: true });
let chrome, server, consoleText = "", waiting;
const stop = () => { chrome?.kill(); server?.stdin.end(); server?.kill(); };
process.on("exit", stop);
const collector = http.createServer((q, r) => { let s = ""; q.on("data", (c) => (s += c)); q.on("end", () => { r.end(); waiting?.(JSON.parse(s)); }); });
await new Promise((r) => collector.listen(0, "127.0.0.1", r));
fs.writeFileSync(path.join(tmp, "public/check.js"), check(`http://127.0.0.1:${collector.address().port}/`));
server = spawn(path.join(here, "target/lazuli/server-build/debug/server"), ["--port", "0", "--assets", path.join(tmp, "public"), "--script", "/check.js"], { stdio: ["pipe", "pipe", "inherit"] });
const url = (await new Promise((r) => readline.createInterface({ input: server.stdout }).once("line", r))).replace("listening on ", "");
/// opens `page` in a new headless Chrome with a profile of its own; what its check posts
const visit = (page, profile) => new Promise((resolve, reject) => {
  const timer = setTimeout(() => reject(new Error("no result: " + (consoleText.match(/CONSOLE[^\n]*/g) ?? []).slice(0, 6).join(" | "))), 60000);
  waiting = (v) => { clearTimeout(timer); resolve(v); };
  consoleText = "";
  chrome = spawn(CHROME, ["--headless=new", "--disable-gpu", "--no-first-run", "--enable-logging=stderr", "--user-data-dir=" + path.join(tmp, profile), page]);
  chrome.stderr.on("data", (c) => (consoleText += c));
}).finally(async () => { chrome.kill(); if (chrome.exitCode === null && chrome.signalCode === null) await new Promise((r) => chrome.once("exit", r)); });
let result, scanner, devicesServed, devices;
try {
  // a page only handhelds have, typed: the app's not-found page, with a 404
  const r = await fetch(url + "/scanner");
  scanner = `typed /scanner: ${r.status}, ${(await r.text()).includes("<h2>Not found</h2>") ? "not-found page" : "other page"}`;
  // a page gated on what only the browser knows: the server sends its fallback
  devicesServed = `served /devices: ${(await (await fetch(url + "/devices")).text()).includes("No Bluetooth here") ? "the fallback" : "the page"}`;
  result = await visit(url + "/editor", "chrome");
  devices = await visit(url + "/devices", "chrome-devices");
} finally { collector.close(); stop(); }
try { fs.rmSync(tmp, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 }); } catch {}
const got = [...files, scanner, devicesServed, ...result, ...devices];
// (the server renders three pages before the installed app's: /scanner and /devices, asked by this script, and
// /editor, typed in Chrome; none after)
const want = [
  "MARKER_CHART: install.Chart.js", "MARKER_EDITOR: install.Editor.js", "MARKER_NATIVE_ONLY: nowhere", "MARKER_SCANNER: nowhere",
  "typed /scanner: 404, not-found page", "served /devices: the fallback",
  "1 /editor: server-rendered, layout true, not installed, The editor needs the app installed, editor chunk fetched false, scanner link false",
  "2 installed true: Editor, editor chunk fetched true, server renders 3",
  "3 /: rendered here, controlled true, installed, Home, chart true, os known true, server renders 3",
  "4 /sync: rendered here, layout true, Folder sync is in the desktop app, server renders 3",
  "devices: layout adopted true, shows what this browser supports, devices chunk fetched true",
];
console.log(got.map((x) => "  " + x).join("\n"));
const ok = JSON.stringify(got) === JSON.stringify(want);
console.log(ok ? "web: gated parts wait for installing; once installed, typed URLs are answered without the server" : "web: differs from\n" + want.map((x) => "  " + x).join("\n"));
process.exit(ok ? 0 : 1);
