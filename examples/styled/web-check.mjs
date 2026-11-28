// The styled example in a real browser: `lazuli build` (Tailwind included), then headless Chrome runs probe.js on the
// page lazuli wrote. The web's platform variant applies (`web:w-8`: the probe is 32px), and the theme's colours.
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
    chrome = spawn(CHROME, ["--headless=new", "--disable-gpu", "--no-first-run", "--enable-logging=stderr", "--user-data-dir=" + fs.mkdtempSync(path.join(os.tmpdir(), "lazuli-styled-")), `http://127.0.0.1:${srv.address().port}/`]);
    chrome.stderr.on("data", (c) => (err += c));
    timer = setTimeout(() => { chrome.kill(); srv.close(); reject(new Error("no result: " + (err.match(/CONSOLE[^\n]*/g) ?? []).slice(0, 4).join(" | "))); }, 25000);
  });
});
const want = "for: the web | probe: 32px | h1: rgb(38, 97, 156) | button: rgb(38, 97, 156) | count: 1";
console.log("  " + result);
const ok = result === want;
console.log(ok ? "web: styled by Tailwind, with the web's variants" : "web: differs from " + want);
process.exit(ok ? 0 : 1);
