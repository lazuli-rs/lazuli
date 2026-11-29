// check.mjs [crates|examples|site|suite]...: Lazuli's checks, as CLAUDE.md lists them, one after another; each
// failure is reported and the rest still run. With no argument: crates, examples and site. CI runs the same script.
//
//   crates    `cargo test` in each crate with tests, and `cargo build` + `cargo test` in cli/
//   examples  each example: `limonite build` (unless its check runs `lazuli build` itself), `node web-check.mjs`
//             (headless Chrome: `CHROME`, else macOS's), then its native tests (`cargo test`, Blitz offscreen;
//             first `lazuli css --platform macos` for an app with a stylesheet)
//   site      `lazuli build --static` in site/
//   router    Solid Router's own tests for the files the port has (harness/solid-router; router/PORTING.md), each
//             run with those files swapped for Lazuli's build: every one must pass. Needs `ROUTER_WORK`, a work folder
//             outside the repository; set up there (Solid Router cloned beside it) if empty.
//   kobalte   Kobalte's own tests for the files the port has (harness/kobalte; ui/PORTING.md), each run with those
//             files swapped for Lazuli's build: every one must pass. Needs `KOBALTE_WORK`, a work folder outside the
//             repository; set up there (Kobalte cloned beside it, its pnpm workspace installed) if empty.
//   suite     Solid's own tests (harness/solid-suite): only the known failures may fail (known-failures-*.txt
//             there); a timing test (timing.txt) that fails gets one more run on its own. Needs `SOLID_WORK`, a work
//             folder outside the repository; set up there (Solid cloned beside it) if empty. Each part's report is
//             kept there (results-signals.json, ..); `check.mjs failing <report>` lists a report's failing tests.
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
// (ui/kobalte joins when its native tests can pass: they need getters on native objects, port's next release;
// ui/PORTING.md's ledger)
const CRATES = ["signals", "universal", "facade", "router", "server", "blitz"];
// Examples whose web-check.mjs builds with `lazuli build` itself
const SELF_BUILT = new Set(["install", "data", "styled", "daisy"]);
// Solid's suite: the pinned commit (Solid 2.0.4); what may fail is listed in harness/solid-suite
const SOLID_COMMIT = "5420b4a";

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
    // (an app with a server: its tests of what the server renders run with the server's features)
    const tests = path.join(ex, "tests");
    const serverTests = fs.existsSync(tests) && fs.readdirSync(tests).some((f) => fs.readFileSync(path.join(tests, f), "utf8").includes('#![cfg(feature = "server")]'));
    if (serverTests) step(`${e}: cargo test --features server`, "cargo", ["test", "--no-default-features", "--features", "server"], ex, testEnv);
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
  const lines = (f) => fs.existsSync(f) ? fs.readFileSync(f, "utf8").split("\n").filter((l) => l && !l.startsWith("#")) : [];
  const timing = new Set(lines(path.join(here, "timing.txt")));
  const run = (which, args) => spawnSync("sh", [path.join(here, "run.sh"), work, ...args], { cwd: root, encoding: "utf8",
    env: { ...process.env, LIMONITE: limonite(), ...(which === "universal" ? { UNIVERSAL: "1" } : {}) } });
  for (const which of ["signals", "universal"]) {
    const name = `suite: Solid's ${which} tests`;
    if (ci) console.log(`::group::${name}`); else console.log(`\n== ${name}`);
    const r = run(which, []);
    process.stdout.write(r.stdout); process.stderr.write(r.stderr);
    const res = path.join(work, "results.json"), kept = path.join(work, `results-${which}.json`);
    if (r.status !== 0 || !fs.existsSync(res)) { if (ci) console.log("::endgroup::"); times.push(`FAIL ${name}: no report`); failed.push(name); continue; }
    fs.copyFileSync(res, kept);
    const count = r.stdout.match(/\d+ of \d+ pass/)?.[0] ?? "no count";
    // Only the known failures may fail (known-failures-<which>.txt); a timing test (timing.txt) that fails is run
    // once more on its own, since the full suite's load can push it over its time limit
    const known = new Set(lines(path.join(here, `known-failures-${which}.txt`)));
    const fails = failing(kept);
    const fresh = fails.filter((t) => !known.has(t));
    const fixed = [...known].filter((t) => !fails.includes(t));
    const retried = [];
    for (const t of fresh.filter((t) => timing.has(t))) {
      const [file, test] = t.split(" > ");
      const again = run(which, [file, "-t", "^" + test.replace(/[.*+?^${}()|[\]\\]/g, "\\$&") + "$"]);
      if (again.status === 0 && fs.existsSync(res) && failing(res).length === 0 && JSON.parse(fs.readFileSync(res, "utf8")).numPassedTests > 0) retried.push(t);
    }
    const still = fresh.filter((t) => !retried.includes(t));
    for (const t of retried) console.log(`passed when run again (a timing test): ${t}`);
    for (const t of still) console.log(`FAILS, and is not a known failure: ${t}`);
    for (const t of fixed) console.log(`now passes (take it out of known-failures-${which}.txt): ${t}`);
    if (ci) console.log("::endgroup::");
    const ok = still.length === 0;
    times.push(`${ok ? "ok  " : "FAIL"} ${name}: ${count}${still.length ? `, ${still.length} new failing` : ""}${retried.length ? `, ${retried.length} passed when run again` : ""}${fixed.length ? `, ${fixed.length} now pass` : ""}`);
    if (!ok) { failed.push(name); if (ci) console.log(`::error::${name}: ${still.length} tests fail that are not known failures`); }
  }
}

// The failing tests in a vitest JSON report, as `<file, from the work folder> > <test>`, sorted
function failing(file) {
  const r = JSON.parse(fs.readFileSync(file, "utf8"));
  const dir = path.dirname(path.resolve(file));
  return r.testResults.flatMap((f) => f.assertionResults.filter((a) => a.status === "failed")
    .map((a) => `${path.relative(dir, f.name)} > ${a.fullName}`)).sort();
}

// Solid Router's tests for the port's files: (the files, PORTED; the test file). router/PORTING.md's phases.
const ROUTER_COMMIT = "7347290";
const ROUTER_TESTS = [
  ["utils", "test/utils.spec.ts"],
  ["utils,routing", "test/route.spec.ts"],
  ["lifecycle", "test/lifecycle.spec.ts"],
  ["routers/history", "test/integration.spec.ts"],
  ["index", "test/browser-history.spec.ts"],
  // (phase 2: the router itself on the port: its factory, components, context, pending state)
  ["index,routing,pending", "test/router.spec.ts"],
  ["index,routing,pending", "test/navigate-commit.spec.tsx"],
  ["index,routing,pending", "test/navigate-relative.spec.tsx"],
  ["index,routing,pending", "test/routes-disposal.spec.tsx"],
  ["index,routing,pending", "test/param-reuse.spec.tsx"],
  ["index,routing,pending", "test/is-routing.spec.tsx"],
  ["index,routing,pending", "test/lazy-routes.spec.tsx"],
  // (2c: links the renderer claims, link clicks through the root events)
  ["index,routing,pending,claims", "test/client-navigation.spec.tsx"],
  ["index,routing,pending,claims", "test/pending-opt-in.spec.tsx"],
  // (a third element: the tests to run, a vitest -t pattern. claims.spec without the two that hand setupLinkClaims
  // a router built in JS; factory.spec without its dev-tier warning (Solid's production build fails it too) and the
  // non-Proxy history wrappers the JS edge doesn't pass (router/PORTING.md's ledger))
  ["index,routing,pending,claims,paths", "test/claims.spec.tsx", "^(?!.*consume a hydration child id).*$"],
  ["index,routing,pending,claims,preload,paths", "test/factory.spec.tsx", "^(?!.*(warns when mounted inside another router|work without Proxy via history utils)).*$"],
  // (2d: typed paths)
  ["index,routing,pending,claims,paths", "test/paths-base.spec.tsx"],
  ["index,routing,pending,claims,paths", "test/base-trailing-slash.spec.tsx"],
  ["index,routing,pending,claims,paths", "test/hash-history.spec.tsx"],
  ["index,routing,pending,claims,preload,routers/scrollRestoration", "test/scroll-restoration.spec.tsx"],
  // (phase 3: query, actions, and the responses they get: redirects, X-Revalidate, respond()'s envelopes, decoded
  // bodies)
  ...["cached-error", "gated-query", "query-preload-adoption-rerun", "navigation-pending", "preload-throw", "full-path-base",
    "query-redirect", "redirect-retained", "submissions-clear-on-navigation", "optimistic-action-atomic-commit",
    "optimistic-action-settle", "action-commit-release"].map((t) => ["index,routing,pending,claims,preload,paths,data/query,data/action", `test/${t}.spec.tsx`]),
];

function router() {
  const work = process.env.ROUTER_WORK;
  if (!work) { failed.push("router: ROUTER_WORK is not set"); console.log("router: set ROUTER_WORK to a work folder outside the repository"); return; }
  const here = path.join(root, "harness/solid-router");
  if (!fs.existsSync(path.join(work, "vitest.lazuli.config.mts"))) {
    const checkout = path.join(path.dirname(path.resolve(work)), "solid-router");
    if (!fs.existsSync(checkout) && !step("router: clone Solid Router", "git", ["clone", "--quiet", "https://github.com/solidjs/solid-router.git", checkout], root)) return;
    if (!step(`router: Solid Router at ${ROUTER_COMMIT}`, "git", ["-C", checkout, "checkout", "--quiet", ROUTER_COMMIT], root)) return;
    if (!step("router: setup", "sh", [path.join(here, "setup.sh"), checkout, work], root)) return;
  }
  // (the config is this repository's: a work folder set up earlier gets the current one)
  fs.copyFileSync(path.join(here, "vitest.config.mts"), path.join(work, "vitest.lazuli.config.mts"));
  fs.copyFileSync(path.join(here, "lazuli.setup.mts"), path.join(work, "lazuli.setup.mts"));
  for (const [ported, test, only] of ROUTER_TESTS) {
    const name = `router: ${test}${only ? " (some)" : ""} (the port's ${ported})`;
    if (ci) console.log(`::group::${name}`); else console.log(`\n== ${name}`);
    const r = spawnSync("sh", [path.join(here, "run.sh"), work, test, ...(only ? ["-t", only] : [])], { cwd: root, encoding: "utf8", env: { ...process.env, LIMONITE: limonite(), PORTED: ported } });
    process.stdout.write(r.stdout); process.stderr.write(r.stderr);
    const res = path.join(work, "results.json");
    const report = fs.existsSync(res) ? JSON.parse(fs.readFileSync(res, "utf8")) : null;
    const fails = report ? failing(res) : [];
    for (const t of fails) console.log(`FAILS: ${t}`);
    if (ci) console.log("::endgroup::");
    const ok = r.status === 0 && report && report.numPassedTests > 0 && fails.length === 0 && report.numFailedTestSuites === 0;
    times.push(`${ok ? "ok  " : "FAIL"} ${name}: ${report ? `${report.numPassedTests} of ${report.numTotalTests} pass` : "no report"}`);
    if (!ok) { failed.push(name); if (ci) console.log(`::error::${name}: ${fails.length} failing`); }
  }
}

// Kobalte's tests for the port's files: (the files, PORTED; the tests, a vitest filter). ui/PORTING.md.
const KOBALTE_COMMIT = "e3b5697";
const KOBALTE_TESTS = [
  ["polymorphic/polymorphic", "src/polymorphic/"],
  ["separator/index", "src/separator/"],
  ["button/index", "src/button/"],
];

function kobalte() {
  const work = process.env.KOBALTE_WORK;
  if (!work) { failed.push("kobalte: KOBALTE_WORK is not set"); console.log("kobalte: set KOBALTE_WORK to a work folder outside the repository"); return; }
  const here = path.join(root, "harness/kobalte");
  if (!fs.existsSync(path.join(work, "packages/core/vitest.lazuli.config.mts"))) {
    const checkout = path.join(path.dirname(path.resolve(work)), "kobalte");
    if (!fs.existsSync(checkout) && !step("kobalte: clone Kobalte", "git", ["clone", "--quiet", "https://github.com/kobaltedev/kobalte.git", checkout], root)) return;
    if (!step(`kobalte: Kobalte at ${KOBALTE_COMMIT}`, "git", ["-C", checkout, "checkout", "--quiet", KOBALTE_COMMIT], root)) return;
    if (!step("kobalte: setup", "sh", [path.join(here, "setup.sh"), checkout, work], root)) return;
  }
  for (const [ported, test] of KOBALTE_TESTS) {
    const name = `kobalte: ${test} (the port's ${ported})`;
    if (ci) console.log(`::group::${name}`); else console.log(`\n== ${name}`);
    const r = spawnSync("sh", [path.join(here, "run.sh"), work, test], { cwd: root, encoding: "utf8", env: { ...process.env, LIMONITE: limonite(), PORTED: ported } });
    process.stdout.write(r.stdout); process.stderr.write(r.stderr);
    const res = path.join(work, "packages/core/results.json");
    const report = fs.existsSync(res) ? JSON.parse(fs.readFileSync(res, "utf8")) : null;
    const fails = report ? failing(res) : [];
    for (const t of fails) console.log(`FAILS: ${t}`);
    if (ci) console.log("::endgroup::");
    const ok = r.status === 0 && report && report.numPassedTests > 0 && fails.length === 0 && report.numFailedTestSuites === 0;
    times.push(`${ok ? "ok  " : "FAIL"} ${name}: ${report ? `${report.numPassedTests} of ${report.numTotalTests} pass` : "no report"}`);
    if (!ok) { failed.push(name); if (ci) console.log(`::error::${name}: ${fails.length} failing`); }
  }
}

const all = { crates, examples, site, suite, router, kobalte };
const asked = process.argv.slice(2);
if (asked[0] === "failing") { for (const f of asked.slice(1)) console.log(failing(f).join("\n")); process.exit(0); }
for (const a of asked) if (!all[a]) { console.error(`check.mjs: no check named ${a} (${Object.keys(all).join(", ")})`); process.exit(2); }
for (const a of asked.length ? asked : ["crates", "examples", "site"]) all[a]();

console.log("\n" + times.join("\n"));
console.log(failed.length ? `\n${failed.length} failed: ${failed.join(", ")}` : "\nall passed");
process.exit(failed.length ? 1 : 0);
