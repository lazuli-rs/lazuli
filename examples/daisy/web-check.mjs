// The daisy example in a real browser: `lazuli build` (Tailwind and daisyUI), then headless Chrome runs probe.js on
// the page lazuli wrote: the app's theme on daisyUI's components, then daisyUI's dark theme.
import http from "node:http";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawn, execFileSync } from "node:child_process";
const dir = import.meta.dirname;
const lazuli = process.env.LAZULI ?? path.resolve(dir, "../../cli/target/debug/lazuli");
execFileSync(lazuli, ["build"], { cwd: dir, stdio: ["ignore", "ignore", "inherit"] });
const out = path.resolve(dir, "target/lazuli/public");
const CHROME = process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const probe = `const report = (t) => fetch("/result", { method: "POST", body: t });\n` + fs.readFileSync(path.join(dir, "probe.js"), "utf8");
const types = { ".js": "text/javascript", ".css": "text/css", ".html": "text/html; charset=utf-8" };
const result = await new Promise((resolve, reject) => {
  let chrome, err = "", timer;
  const srv = http.createServer((q, r) => {
    if (q.url === "/result") { let s = ""; q.on("data", (c) => (s += c)); q.on("end", () => { r.end(); chrome.kill(); srv.close(); clearTimeout(timer); resolve(s); }); return; }
    if (q.url === "/") {
      r.setHeader("content-type", types[".html"]);
      r.end(fs.readFileSync(path.join(out, "index.html"), "utf8").replace("</body>", `<script type=module>${probe}</script></body>`));
      return;
    }
    const f = path.join(out, path.basename(q.url));
    if (fs.existsSync(f)) { r.setHeader("content-type", types[path.extname(f)] ?? "application/octet-stream"); r.end(fs.readFileSync(f)); return; }
    r.statusCode = 404; r.end();
  });
  srv.listen(0, "127.0.0.1", () => {
    chrome = spawn(CHROME, ["--headless=new", "--disable-gpu", "--no-first-run", "--enable-logging=stderr", "--user-data-dir=" + fs.mkdtempSync(path.join(os.tmpdir(), "lazuli-daisy-")), `http://127.0.0.1:${srv.address().port}/`]);
    chrome.stderr.on("data", (c) => (err += c));
    timer = setTimeout(() => { chrome.kill(); srv.close(); reject(new Error("no result: " + (err.match(/CONSOLE[^\n]*/g) ?? []).slice(0, 4).join(" | "))); }, 25000);
  });
});
const want = "primary: rgb(38, 97, 156) | secondary: rgb(217, 180, 74) | btn radius: 8px | count: 1 | theme: dark (card changed)";
console.log("  " + result);
const ok = result === want;
console.log(ok ? "web: daisyUI's components, in the app's theme and in dark" : "web: differs from " + want);
process.exit(ok ? 0 : 1);
