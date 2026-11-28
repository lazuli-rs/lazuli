// node harness/size.mjs <example dir> [--solid <dir with solid-js, @solidjs/web, @solidjs/signals 2.0.4>]
//
// Where an example's web build's size is (after `limonite size` in it, which writes target/js and target/js-size):
//   * minified and brotli (esbuild, as SIZE.md measures), and how much of it is rt.js;
//   * the kept functions by what they are (Rust path), before minifying;
//   * patterns that are Rust's in the output (labelled blocks, panic sites, integer wrapping, ...);
//   * with --solid, Solid's own counter (solid-counter.js) bundled the same way, and the functions both keep,
//     each minified alike (names kept).
// A Solid to compare with: `npm install --no-package-lock --legacy-peer-deps solid-js@2.0.4 @solidjs/web@2.0.4` in an
// empty folder outside the repository.
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import zlib from "node:zlib";
import { spawnSync } from "node:child_process";
const args = process.argv.slice(2);
const dir = path.resolve(args[0] ?? ".");
const solidAt = args.indexOf("--solid") >= 0 ? path.resolve(args[args.indexOf("--solid") + 1]) : null;
const name = path.basename(dir);
const js = path.join(dir, "target/js", name + ".js"), graphFile = path.join(dir, "target/js-size", name + ".graph.json");
if (!fs.existsSync(js) || !fs.existsSync(graphFile)) { console.error(`size: run \`node ../../../limonite/bin/limonite.mjs size\` in ${dir} first`); process.exit(1); }
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "lazuli-size-"));
const esbuild = (a, cwd) => { const r = spawnSync("npx", ["--yes", "esbuild", ...a, "--log-level=error"], { cwd, encoding: "utf8" }); if (r.status !== 0) { console.error(r.stderr); process.exit(1); } };
const kb = (n) => (n / 1024).toFixed(1) + " KB";
const br = (b) => zlib.brotliCompressSync(b).length;

// 1. the bundle
const bundle = (entry, cwd, out, extra = []) => { esbuild([entry, "--bundle", "--format=esm", `--outfile=${out}`, ...extra], cwd); return fs.readFileSync(out); };
const min = bundle(js, dir, path.join(tmp, "min.js"), ["--minify", `--metafile=${path.join(tmp, "meta.json")}`]);
const meta = JSON.parse(fs.readFileSync(path.join(tmp, "meta.json"), "utf8")), inputs = Object.values(meta.outputs)[0].inputs;
const rt = Object.entries(inputs).filter(([k]) => k.endsWith("rt.js")).reduce((a, [, v]) => a + v.bytesInOutput, 0);
console.log(`${name}: ${kb(min.length)} minified, ${kb(br(min))} brotli; rt.js ${kb(rt)} of the minified bundle`);

// 2. what the kept functions are
const g = JSON.parse(fs.readFileSync(graphFile, "utf8"));
const rules = [
  ["drop glue", /drop_in_place|::Drop::drop/], ["clone impls", /::clone\b|Clone::clone|\$copy/],
  ["panics, unwrap, bounds, borrow errors", /panicking|unwrap_failed|expect_failed|panic_bounds|slice_\w*index|BorrowError|BorrowMutError|handle_alloc_error|capacity_overflow/],
  ["RefCell / Cell", /core::cell::/], ["Rc / Weak", /alloc::rc::/], ["Vec / allocator", /alloc::raw_vec|alloc::vec|alloc::alloc|core::alloc/],
  ["formatting", /core::fmt|alloc::fmt|::fmt\b/], ["iterators", /core::iter|Iterator::/], ["Option / Result helpers", /core::option::|core::result::/],
  ["closure call shims", /ops::FnMut::call_mut|ops::FnOnce::call_once|ops::Fn::call|function::impls/], ["thread-locals", /thread::local|LocalKey/],
  ["strings", /alloc::string|core::str/],
];
const by = new Map();
let total = 0;
for (const [n, f] of Object.entries(g.fns)) {
  total += f.bytes;
  const cat = rules.find(([, re]) => re.test(f.path ?? n))?.[0] ?? (f.crate === "(constants)" ? "constants: vtables, closure environments, statics" : `code of ${f.crate}`);
  by.set(cat, (by.get(cat) ?? 0) + f.bytes);
}
console.log(`\nkept functions by what they are (${kb(total)} before minifying)`);
for (const [k, v] of [...by].sort((a, b) => b[1] - a[1])) console.log(`  ${kb(v).padStart(9)} ${(100 * v / total).toFixed(0).padStart(3)}%  ${k}`);

// 3. Rust's patterns, in the output minified with names kept
const named = (entry, cwd, out) => bundle(entry, cwd, out, ["--minify-whitespace", "--minify-syntax"]).toString();
const ours = named(js, dir, path.join(tmp, "named.js"));
const patterns = [
  ["labelled blocks and breaks (control flow rebuilt from MIR)", /\bL\d+:|break L\d+/g],
  ["panic sites with message and location", /\$panic\("(?:[^"\\]|\\.)*"(?:,"(?:[^"\\]|\\.)*")?\)/g],
  ["integer wrapping (>>>0, |0)", />>>0|\|0\b/g],
  ["Option from an array read", /[\w.$]+\[[^\]]+\]===void 0\?null:[\w.$]+\[[^\]]+\]/g],
  ["enum variants rebuilt on a read (X.V(t.$v._0))", /\w+\.\w+\([\w.$]+\.\$v\._\d\)/g],
  ["$clone() calls", /\.\$clone\(\)/g],
];
console.log(`\nRust's patterns in the output (${kb(ours.length)} minified, names kept)`);
for (const [label, re] of patterns) { const m = ours.match(re) ?? []; const b = m.reduce((a, x) => a + x.length, 0); console.log(`  ${String(m.length).padStart(5)} sites ${kb(b).padStart(9)}  ${label}`); }

// 4. against Solid's own counter
if (solidAt) {
  fs.copyFileSync(path.join(import.meta.dirname, "solid-counter.js"), path.join(solidAt, "lazuli-solid-counter.js"));
  try {
    const smin = bundle("lazuli-solid-counter.js", solidAt, path.join(tmp, "solid.min.js"), ["--minify"]);
    const theirs = named("lazuli-solid-counter.js", solidAt, path.join(tmp, "solid-named.js"));
    console.log(`\nSolid's counter: ${kb(smin.length)} minified, ${kb(br(smin))} brotli (ours ${(br(min) / br(smin)).toFixed(1)}x)`);
    const fnText = (src, n) => {
      const m = new RegExp(`\\bfunction ${n.replace(/\$/g, "\\$")}\\(`).exec(src); if (!m) return null;
      let j = src.indexOf("{", m.index), d = 0;
      for (; j < src.length; j++) { const c = src[j]; if (c === '"' || c === "'" || c === "`") { for (j++; j < src.length && src[j] !== c; j++) if (src[j] === "\\") j++; } else if (c === "{") d++; else if (c === "}" && --d === 0) break; }
      return src.slice(m.index, j + 1);
    };
    const solidFns = new Set([...theirs.matchAll(/\bfunction (\w+)\(/g)].map((m) => m[1]));
    const mine = new Set(Object.entries(g.fns).filter(([, f]) => f.crate === "lazuli_signals").map(([n]) => n.replace(/\$.*/, "")));
    let a = 0, b = 0, n = 0;
    const rows = [];
    for (const f of mine) { if (!solidFns.has(f)) continue; const x = fnText(ours, f), y = fnText(theirs, f); if (!x || !y) continue; a += x.length; b += y.length; n++; rows.push([f, x.length, y.length]); }
    console.log(`signals functions in both: ${n} of ours ${mine.size}; their text ${kb(a)} against Solid's ${kb(b)} (${(a / b).toFixed(1)}x)`);
    for (const [f, x, y] of rows.sort((p, q) => (q[1] - q[2]) - (p[1] - p[2])).slice(0, 12)) console.log(`  ${f.padEnd(26)} ${String(x).padStart(6)} B  Solid ${String(y).padStart(5)} B  ${(x / y).toFixed(1)}x`);
  } finally { fs.rmSync(path.join(solidAt, "lazuli-solid-counter.js"), { force: true }); }
}
fs.rmSync(tmp, { recursive: true, force: true });
