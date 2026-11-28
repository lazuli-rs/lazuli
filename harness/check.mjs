// check.mjs [crates|examples|site|suite]...: Lazuli's checks, as CLAUDE.md lists them, one after another; each
// failure is reported and the rest still run. With no argument: crates, examples and site. CI runs the same script.
//
//   crates    `cargo test` in each crate with tests, and `cargo build` + `cargo test` in cli/
//   examples  each example: `limonite build` (unless its check runs `lazuli build` itself), `node web-check.mjs`
//             (headless Chrome: `CHROME`, else macOS's), then its native tests (`cargo test`, Blitz offscreen;
//             first `lazuli css --platform macos` for an app with a stylesheet)
//   site      `lazuli build --static` in site/
//   suite     Solid's own tests (harness/solid-suite): must pass at least as many as SUITE_MIN says, else the
//             failing tests are listed. Needs `SOLID_WORK`, a work folder outside the repository; set up there (Solid
//             cloned beside it) if empty. Each part's report is kept there (results-signals.json, ..);
//             `check.mjs failing <report>` lists a report's failing tests, to compare two runs.
//
// Limonite is `LIMONITE` (a checkout's bin/limonite.mjs), else the installed `limonite` command's (`cargo install
// limonite-cli`; `limonite home` installs it on first use, as lazuli does). `CHECK_TARGET_DIR` puts every
// `cargo test` in one target folder, so the crates they share are built once (CI caches it); builds whose output a
// check looks for in the crate's own target/ (the CLI, `limonite build`, `lazuli build`) keep it.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const root = path.resolve(import.meta.dirname, "..");
// (looked up only when a check needs it: `crates` runs without Limonite)
let limoniteJs;
function limonite() {
  if (limoniteJs) return limoniteJs;
  if (process.env.LIMONITE) return (limoniteJs = process.env.LIMONITE);
  const h = spawnSync("limonite", ["home"], { encoding: "utf8", stdio: ["ignore", "pipe", "inherit"] });
  if (h.error || h.status !== 0) { console.error("check: no Limonite: `cargo install limonite-cli --version '^0.1'` (or set LIMONITE to a checkout's bin/limonite.mjs)"); process.exit(1); }
  return (limoniteJs = path.join(h.stdout.trim(), "bin/limonite.mjs"));
}
const lazuli = path.join(root, "cli/target/debug/lazuli");
const ci = !!process.env.GITHUB_ACTIONS;
const testEnv = process.env.CHECK_TARGET_DIR ? { CARGO_TARGET_DIR: path.resolve(process.env.CHECK_TARGET_DIR) } : {};

// Crates whose `cargo test` checks something (the others are built by the examples)
const CRATES = ["signals", "universal", "facade", "server", "blitz"];
// Examples whose web-check.mjs builds with `lazuli build` itself
const SELF_BUILT = new Set(["install", "data", "styled", "daisy"]);
// Solid's suite: the pinned commit (Solid 2.0.4) and the least that must pass (README.md there)
const SOLID_COMMIT = "5420b4a";
const SUITE_MIN = { signals: 6666, universal: 55 };

const failed = [];
const times = [];
function step(name, cmd, args, cwd, env = {}) {
  if (ci) console.log(`::group::${name}`); else console.log(`\n== ${name}`);
  const t = Date.now();
  const r = spawnSync(cmd, args, { cwd, stdio: "inherit", env: { ...process.env, ...env } });
  const s = Math.round((Date.now() - t) / 1000);
  if (ci) console.log("::endgroup::");
  const ok = r.status === 0;
  times.push(`${ok ? "ok  " : "FAIL"} ${name} (${s}s)`);
  if (!ok) { failed.push(name); if (ci) console.log(`::error::${name} failed`); else console.log(`-- ${name} failed`); }
  return ok;
}

function crates() {
  for (const c of CRATES) step(`${c}: cargo test`, "cargo", ["test"], path.join(root, c), testEnv);
  if (cli()) step("cli: cargo test", "cargo", ["test"], path.join(root, "cli"));
}

// The lazuli command the examples and the site use: built once per run, always (a binary left from an earlier
// build, as CI's cache restores, may be of older sources; cargo rebuilds only what changed)
let cliBuilt;
function cli() {
  if (cliBuilt === undefined) cliBuilt = step("cli: cargo build", "cargo", ["build"], path.join(root, "cli"));
  return cliBuilt;
}

function examples() {
  if (!cli()) return;
  const dir = path.join(root, "examples");
  for (const e of fs.readdirSync(dir).sort()) {
    const ex = path.join(dir, e);
    if (!fs.existsSync(path.join(ex, "web-check.mjs"))) continue;
    if (SELF_BUILT.has(e) || step(`${e}: limonite build`, "node", [limonite(), "build"], ex))
      step(`${e}: web-check`, "node", ["web-check.mjs"], ex, { LAZULI: lazuli });
    // (an app with a stylesheet: its native tests style Blitz with the one built for macOS)
    const styled = fs.readFileSync(path.join(ex, "Cargo.toml"), "utf8").includes("[package.metadata.lazuli.css]");
    if (!styled || step(`${e}: lazuli css --platform macos`, lazuli, ["css", "--platform", "macos"], ex))
      step(`${e}: cargo test`, "cargo", ["test"], ex, testEnv);
  }
}

function site() {
  if (cli()) step("site: lazuli build --static", lazuli, ["build", "--static"], path.join(root, "site"));
}

function suite() {
  const work = process.env.SOLID_WORK;
  if (!work) { failed.push("suite: SOLID_WORK is not set"); console.log("suite: set SOLID_WORK to a work folder outside the repository"); return; }
  const here = path.join(root, "harness/solid-suite");
  if (!fs.existsSync(path.join(work, ".solid-src"))) {
    const solid = path.join(path.dirname(path.resolve(work)), "solid");
    if (!fs.existsSync(solid) && !step("suite: clone Solid", "git", ["clone", "--quiet", "https://github.com/solidjs/solid.git", solid], root)) return;
    if (!step(`suite: Solid at ${SOLID_COMMIT}`, "git", ["-C", solid, "checkout", "--quiet", SOLID_COMMIT], root)) return;
    if (!step("suite: setup", "sh", [path.join(here, "setup.sh"), solid, work], root)) return;
  }
  for (const [which, min] of Object.entries(SUITE_MIN)) {
    const name = `suite: Solid's ${which} tests (at least ${min})`;
    if (ci) console.log(`::group::${name}`); else console.log(`\n== ${name}`);
    const r = spawnSync("sh", [path.join(here, "run.sh"), work], { cwd: root, encoding: "utf8", env: { ...process.env, LIMONITE: limonite(), ...(which === "universal" ? { UNIVERSAL: "1" } : {}) } });
    process.stdout.write(r.stdout); process.stderr.write(r.stderr);
    if (ci) console.log("::endgroup::");
    const m = r.stdout.match(/(\d+) of (\d+) pass/);
    const ok = r.status === 0 && m && +m[1] >= min;
    times.push(`${ok ? "ok  " : "FAIL"} ${name}: ${m ? m[0] : "no count"}`);
    // (each part's results kept: results-signals.json, results-universal.json)
    const res = path.join(work, "results.json"), kept = path.join(work, `results-${which}.json`);
    if (fs.existsSync(res)) fs.copyFileSync(res, kept);
    if (!ok) {
      failed.push(name);
      if (ci) console.log(`::error::${name}: ${m ? m[0] : "no count"}`);
      // which tests fail, to compare with a run that passed (`node harness/check.mjs failing <results.json>`)
      if (fs.existsSync(kept)) { if (ci) console.log(`::group::${which}: the failing tests`); console.log(failing(kept).join("\n")); if (ci) console.log("::endgroup::"); }
    }
  }
}

// The failing tests in a vitest JSON report, as `file > test`, sorted
function failing(file) {
  const r = JSON.parse(fs.readFileSync(file, "utf8"));
  return r.testResults.flatMap((f) => f.assertionResults.filter((a) => a.status === "failed")
    .map((a) => `${path.basename(f.name)} > ${a.fullName}`)).sort();
}

const all = { crates, examples, site, suite };
const asked = process.argv.slice(2);
if (asked[0] === "failing") { for (const f of asked.slice(1)) console.log(failing(f).join("\n")); process.exit(0); }
for (const a of asked) if (!all[a]) { console.error(`check.mjs: no check named ${a} (${Object.keys(all).join(", ")})`); process.exit(2); }
for (const a of asked.length ? asked : ["crates", "examples", "site"]) all[a]();

console.log("\n" + times.join("\n"));
console.log(failed.length ? `\n${failed.length} failed: ${failed.join(", ")}` : "\nall passed");
process.exit(failed.length ? 1 : 0);
