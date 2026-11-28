// TodoMVC in a real browser: serves target/js (after `limonite build`), opens it in headless Chrome, and has the page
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
for (let i = 0; i < 100 && !document.querySelector(".new-todo"); i++) await w(30);
const $ = (s) => [...document.querySelectorAll(s)];
const labels = () => $(".todo-list li").map((l) => l.textContent).join("|");
const count = () => document.querySelector(".todo-count")?.textContent ?? "(no footer)";
const log = [];
const input = document.querySelector(".new-todo");
const add = async (text) => {
  input.value = text; input.dispatchEvent(new Event("input", { bubbles: true })); await w(10);
  input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })); await w(20);
};
log.push(count());
await add("Buy milk"); await add("Walk dog");
log.push(labels(), count(), "input=" + input.value);
$(".toggle")[0].click(); await w(20);
log.push(count(), $(".completed").length + " completed");
const tab = (t) => $(".footer button").find((b) => b.textContent === t);
tab("Active").click(); await w(20); log.push(labels(), $(".selected").map((b) => b.textContent).join(","));
tab("Completed").click(); await w(20); log.push(labels());
tab("All").click(); await w(20); log.push(labels());
const label = (i) => $(".todo-list li label")[i];
label(1).dispatchEvent(new MouseEvent("dblclick", { bubbles: true })); await w(30);
const edit = document.querySelector(".edit");
log.push($(".editing").length + " editing", "focused=" + (document.activeElement === edit), "edit=" + edit?.value);
edit.value = "Walk dog now"; edit.dispatchEvent(new Event("input", { bubbles: true })); await w(10);
edit.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })); await w(30);
log.push(labels(), $(".edit").length + " edit fields");
label(1).dispatchEvent(new MouseEvent("dblclick", { bubbles: true })); await w(30);
const edit2 = document.querySelector(".edit");
edit2.value = "zzz"; edit2.dispatchEvent(new Event("input", { bubbles: true })); await w(10);
edit2.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); await w(30);
log.push(labels());
document.querySelector(".clear-completed").click(); await w(20); log.push(labels());
$(".destroy")[0].click(); await w(20); log.push(labels() || "(empty)", count());
await fetch("/result", { method: "POST", body: JSON.stringify(log) });
`;
const result = await new Promise((resolve, reject) => {
  let chrome, err = "", timer;
  const srv = http.createServer((q, r) => {
    if (q.url === "/result") { let s = ""; q.on("data", (c) => (s += c)); q.on("end", () => { r.end(); chrome.kill(); srv.close(); clearTimeout(timer); resolve(JSON.parse(s)); }); return; }
    if (q.url === "/") { r.setHeader("content-type", "text/html; charset=utf-8"); r.end(`<!doctype html><meta charset=utf-8><body><div id=app></div><script type=module src=/todomvc.js></script><script type=module>${page}</script>`); return; }
    const f = path.join(out, path.basename(q.url));
    if (q.url.endsWith(".js") && fs.existsSync(f)) { r.setHeader("content-type", "text/javascript"); r.end(fs.readFileSync(f)); return; }
    r.statusCode = 404; r.end();
  });
  srv.listen(0, "127.0.0.1", () => {
    chrome = spawn(CHROME, ["--headless=new", "--disable-gpu", "--no-first-run", "--enable-logging=stderr", "--user-data-dir=" + fs.mkdtempSync(path.join(os.tmpdir(), "lazuli-todomvc-")), `http://127.0.0.1:${srv.address().port}/`]);
    chrome.stderr.on("data", (c) => (err += c));
    timer = setTimeout(() => { chrome.kill(); srv.close(); reject(new Error("no result: " + (err.match(/CONSOLE[^\n]*/g) ?? []).slice(0, 4).join(" | "))); }, 25000);
  });
});
const want = ["(no footer)", "✓Buy milk×|✓Walk dog×", "2 items left", "input=", "1 item left", "1 completed", "✓Walk dog×", "Active", "✓Buy milk×", "✓Buy milk×|✓Walk dog×", "1 editing", "focused=true", "edit=Walk dog", "✓Buy milk×|✓Walk dog now×", "0 edit fields", "✓Buy milk×|✓Walk dog now×", "✓Walk dog now×", "(empty)", "(no footer)"];
console.log(result.map((x) => "  " + x).join("\n"));
const ok = JSON.stringify(result) === JSON.stringify(want);
console.log(ok ? "web: TodoMVC behaves as in Blitz" : "web: differs from " + JSON.stringify(want));
process.exit(ok ? 0 : 1);
