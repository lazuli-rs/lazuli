//! Lazuli's site, and Limonite's under /limonite, written in Lazuli: rendered on a server (`lazuli serve`), saved
//! page by page for GitHub Pages (`lazuli build --static`), and hydrated in the browser. The two are one app; each
//! section has its own navigation, footer and theme (Limonite's: data-theme="limonite", app.css).
#![allow(non_snake_case)]
use lazuli::{component, flow::fragment, view, Children, Show, Value, R};
use lazuli_router::{location, use_param, Route, Router, Routes, A};

const REPO: &str = "https://github.com/lazuli-rs/lazuli";
/// "Suggest a crate" (Lazuli's Ecosystem page) and "Suggest one" (Limonite's drop-ins): each project's issue form
const SUGGEST_LAZULI: &str = "https://github.com/lazuli-rs/lazuli/issues/new?template=ecosystem.yml";
const SUGGEST_LIMONITE: &str = "https://github.com/lazuli-rs/limonite/issues/new?template=suggest.yml";

/// An entry of data/ecosystem.toml (Lazuli's) or limonite's ecosystem.toml (build.rs checks each)
pub struct Entry { pub project: &'static str, pub kind: &'static str, pub name: &'static str, pub replaces: Option<&'static str>, pub what: &'static str, pub link: &'static str, pub by: &'static str, pub on_port: bool }
/// A crate of Limonite's survey (build.rs, from limonite's survey/results and survey/expected.toml): its differing
/// tests grouped by category, each group with its reason
pub struct SurveyCrate { pub name: &'static str, pub version: &'static str, pub native: u32, pub same: u32, pub problem: Option<&'static str>, pub groups: &'static [(&'static str, &'static str, &'static [&'static str])] }
include!(concat!(env!("OUT_DIR"), "/data.rs"));
const SURVEY_REPORT: &str = "https://github.com/lazuli-rs/limonite/blob/main/survey/REPORT.md";
const LIMONITE_REPO: &str = "https://github.com/lazuli-rs/limonite";

/// Whether the page is Limonite's (its section of the site)
fn in_limonite() -> bool { let l = location(); l == "/limonite" || l.starts_with("/limonite/") }

pub fn app() -> R<Value> {
    view! {
        <Router>
            <div data-theme={move || in_limonite().then_some("limonite")} class="flex min-h-screen flex-col bg-base-100 text-base-content">
                <Show when={move || in_limonite()} fallback={|| view! { <LazuliNav/> }}><LimoniteNav/></Show>
                <main class="flex-1">
                    <Routes>
                        <Route path="/" view={Home}/>
                        <Route path="/start" view={Start}/>
                        <Route path="/examples" view={Examples}/>
                        <Route path="/ecosystem" view={Ecosystem}/>
                        <Route path="/limonite" view={Limonite}/>
                        <Route path="/limonite/start" view={LimoniteStart}/>
                        <Route path="/limonite/crates" view={Crates}/>
                        <Route path="/limonite/crates/:crate" view={SurveyPage}/>
                        <Route path="/limonite/drop-ins" view={DropIns}/>
                        <Route path="/*rest" view={NotFound} not_found/>
                    </Routes>
                </main>
                <Show when={move || in_limonite()} fallback={|| view! { <LazuliFooter/> }}><LimoniteFooter/></Show>
            </div>
        </Router>
    }
}

#[component]
fn LimoniteNav() -> R<Value> {
    view! {
        <header class="navbar flex-wrap gap-y-1 border-b border-base-300 bg-base-100 px-4 lg:px-8">
            <div class="flex-1">
                <A href={"/limonite".to_string()} class={"text-xl font-bold text-primary".to_string()}>"Limonite"</A>
            </div>
            <nav class="flex flex-wrap items-center gap-1">
                <A href={"/limonite/start".to_string()} class={"btn btn-ghost btn-sm".to_string()}>"Get started"</A>
                <A href={"/limonite/crates".to_string()} class={"btn btn-ghost btn-sm".to_string()}>"Crates"</A>
                <A href={"/limonite/drop-ins".to_string()} class={"btn btn-ghost btn-sm".to_string()}>"Drop-ins"</A>
                <a href={LIMONITE_REPO} class="btn btn-ghost btn-sm">"GitHub"</a>
                <A href={"/".to_string()} class={"btn btn-ghost btn-sm".to_string()}>"Lazuli →"</A>
            </nav>
        </header>
    }
}

#[component]
fn LimoniteFooter() -> R<Value> {
    view! {
        <footer class="border-t border-base-300 px-4 py-8 text-center text-sm opacity-70 lg:px-8">
            <p>"Limonite: MIT OR Apache-2.0. Part of " <A href={"/".to_string()} class={"link".to_string()}>"lazuli-rs"</A> "."</p>
            <p class="mt-1">"This site is a Lazuli app, compiled to JavaScript by Limonite."</p>
        </footer>
    }
}

#[component]
fn LazuliNav() -> R<Value> {
    view! {
        <header class="navbar flex-wrap gap-y-1 border-b border-base-300 bg-base-100 px-4 lg:px-8">
            <div class="flex-1">
                <A href={"/".to_string()} class={"text-xl font-bold text-primary".to_string()}>"Lazuli"</A>
            </div>
            <nav class="flex flex-wrap items-center gap-1">
                <A href={"/start".to_string()} class={"btn btn-ghost btn-sm".to_string()}>"Get started"</A>
                <A href={"/examples".to_string()} class={"btn btn-ghost btn-sm".to_string()}>"Examples"</A>
                <A href={"/ecosystem".to_string()} class={"btn btn-ghost btn-sm".to_string()}>"Ecosystem"</A>
                <A href={"/limonite".to_string()} class={"btn btn-ghost btn-sm".to_string()}>"Limonite"</A>
                <a href={REPO} class="btn btn-ghost btn-sm">"GitHub"</a>
            </nav>
        </header>
    }
}

#[component]
fn LazuliFooter() -> R<Value> {
    view! {
        <footer class="border-t border-base-300 px-4 py-8 text-center text-sm opacity-70 lg:px-8">
            <p>"MIT OR Apache-2.0. Based on " <a class="link" href="https://github.com/solidjs/solid">"Solid"</a> " (MIT, Ryan Carniato)."</p>
            <p class="mt-1">"This site is a Lazuli app, rendered ahead of time for GitHub Pages."</p>
        </footer>
    }
}

/// A page's width and spacing
#[component]
fn Page(children: Children) -> R<Value> {
    view! { <div class="mx-auto max-w-4xl px-4 py-12 lg:px-8">{children}</div> }
}

/// A block of code (no highlighting yet)
#[component]
fn Code(text: String) -> R<Value> {
    view! { <pre class="overflow-x-auto rounded-box bg-neutral p-4 text-[13px] leading-relaxed text-neutral-content"><code>{text}</code></pre> }
}

const COUNTER: &str = r#"use lazuli::{signal, view, Value, R};

pub fn app() -> R<Value> {
    let count = signal(0);
    view! {
        <div class="counter">
            <span>"count: " {count}</span>
            <button on:click={move |_| count.update(|c| *c += 1)}>
                "+1"
            </button>
        </div>
    }
}"#;

const FEATURES: &[(&str, &str)] = &[
    ("Solid's reactivity, in Rust", "Signals, memos, effects, stores and async values, ported close to Solid 2.0's source. Solid's own test suite runs against Lazuli's JavaScript build."),
    ("One app, every platform", "The browser, through Limonite; macOS, iOS and Android in the platform's webview; and Blitz, a native renderer, on the desktop."),
    ("Platforms in the code", "Mark an element or a page for some platforms only, and check at run time what a device supports, so a part of an app exists only where it works."),
    ("Full-stack", "A router, server functions, server rendering with hydration, data loaded with the page, code splitting, #\u{2060}[wasm] functions, and installable web apps."),
    ("Styles without Node", "Tailwind CSS and daisyUI, pinned in Cargo.toml and fetched with checksums: one stylesheet for every platform, with ios:, mobile: and web: variants."),
    ("A CLI", "lazuli serve --watch rebuilds and reloads; lazuli run --platform ios starts the app in the simulator; source maps take DevTools back to your Rust."),
];

fn Home() -> R<Value> {
    let cards = fragment(FEATURES.iter().map(|(title, text)| view! {
        <div class="card border border-base-300 bg-base-100">
            <div class="card-body">
                <h3 class="card-title text-lg">{*title}</h3>
                <p class="opacity-80">{*text}</p>
            </div>
        </div>
    }).collect::<R<Vec<_>>>()?);
    view! {
        <div>
            <section class="bg-base-200">
                <div class="mx-auto grid max-w-6xl items-center gap-10 px-4 py-16 lg:grid-cols-2 lg:px-8">
                    <div>
                        <h1 class="text-5xl font-bold tracking-tight">"Write it once."<br/><span class="text-primary">"Run it everywhere."</span></h1>
                        <p class="mt-6 text-lg opacity-80">"Lazuli is a Rust UI framework based on Solid 2.0. One app runs in the browser, on the desktop and on mobile."</p>
                        <div class="mt-8 flex flex-wrap gap-3">
                            <A href={"/start".to_string()} class={"btn btn-primary".to_string()}>"Get started"</A>
                            <a href={REPO} class="btn btn-outline">"View on GitHub"</a>
                        </div>
                        <p class="mt-6 text-sm opacity-60">"Early and unreleased: nothing is on crates.io yet."</p>
                    </div>
                    <Code text={COUNTER.to_string()}/>
                </div>
            </section>
            <Page>
                <div class="grid gap-4 md:grid-cols-2">{cards.clone()}</div>
                <div class="mt-12 rounded-box border border-base-300 p-6">
                    <h2 class="text-2xl font-bold">"Built on Limonite"</h2>
                    <p class="mt-2 opacity-80">"In the browser, Lazuli apps are compiled to JavaScript by Limonite, a Rust to JavaScript compiler that keeps Rust's behaviour."</p>
                    <A href={"/limonite".to_string()} class={"btn btn-sm btn-secondary mt-4".to_string()}>"About Limonite"</A>
                </div>
            </Page>
        </div>
    }
}

fn Start() -> R<Value> {
    view! {
        <Page>
            <h1 class="text-4xl font-bold">"Get started"</h1>
            <p class="mt-4 opacity-80">"Lazuli isn't on crates.io yet: you build it from its repositories. You need rustup, Node 20 or later, and macOS; Xcode for iOS, and Android Studio's SDK and NDK for Android."</p>
            <h2 class="mt-10 text-2xl font-bold">"1. Limonite"</h2>
            <p class="mt-2 opacity-80">"Lazuli's web builds use Limonite, which needs a pinned nightly toolchain of its own. Your apps stay on stable Rust."</p>
            <div class="mt-4"><Code text={"git clone https://github.com/lazuli-rs/limonite\ncd limonite\nrustup toolchain install nightly-2026-11-24 --component rust-src rustc-dev llvm-tools\n./build-sysroot.sh".to_string()}/></div>
            <h2 class="mt-10 text-2xl font-bold">"2. Lazuli and its command"</h2>
            <p class="mt-2 opacity-80">"Clone it beside Limonite, then install the lazuli command."</p>
            <div class="mt-4"><Code text={"cd ..\ngit clone https://github.com/lazuli-rs/lazuli\ncd lazuli\ncargo install --path cli".to_string()}/></div>
            <h2 class="mt-10 text-2xl font-bold">"3. An app"</h2>
            <p class="mt-2 opacity-80">"Run an example in the browser, rebuilt and reloaded when you edit it, then natively."</p>
            <div class="mt-4"><Code text={"cd examples/todomvc\nlazuli serve --watch          # http://127.0.0.1:8080\nlazuli run --platform macos   # a window\nlazuli run --platform ios     # the iOS simulator".to_string()}/></div>
            <p class="mt-8 opacity-80">"Next, " <A href={"/examples".to_string()} class={"link link-primary".to_string()}>"the examples"</A> ", each with what to try."</p>
        </Page>
    }
}

const EXAMPLES: &[(&str, &str)] = &[
    ("counter", "a signal, a view, an event"),
    ("flow", "<Show>, keyed <For>, components, input"),
    ("todomvc", "the classic TodoMVC"),
    ("router", "routes, a parameter, back, not found, lazy routes"),
    ("serverfn", "server functions (#[get], #[post], ...)"),
    ("wasmfn", "#[wasm] functions"),
    ("ssr", "server rendering and hydration, a lazy route"),
    ("install", "installing in the browser, gated parts, platforms, capabilities"),
    ("data", "server functions' data in pages (resource)"),
    ("styled", "Tailwind CSS, one stylesheet for every platform"),
    ("daisy", "daisyUI: its components, a theme of the app's own, dark"),
];

fn Examples() -> R<Value> {
    let rows = fragment(EXAMPLES.iter().map(|(name, what)| {
        let href = format!("{REPO}/tree/main/examples/{name}");
        view! { <tr><td><a class="link link-primary font-mono" href={href}>{*name}</a></td><td>{*what}</td></tr> }
    }).collect::<R<Vec<_>>>()?);
    view! {
        <Page>
            <h1 class="text-4xl font-bold">"Examples"</h1>
            <p class="mt-4 opacity-80">"Each is an app in the repository's examples folder: lazuli serve runs it in the browser, lazuli run --platform macos|ios|android natively. The examples guide says what to try in each."</p>
            <div class="mt-8 overflow-x-auto">
                <table class="table">
                    <thead><tr><th>"Example"</th><th>"What it shows"</th></tr></thead>
                    <tbody>{rows.clone()}</tbody>
                </table>
            </div>
        </Page>
    }
}

/// The survey in one line, from its data
fn survey_line() -> String {
    let (same, total) = SURVEY.iter().fold((0u32, 0u32), |(s, t), c| (s + c.same, t + c.native));
    let unexplained: usize = SURVEY.iter().flat_map(|c| c.groups).filter(|g| g.0 == "unexplained").map(|g| g.2.len()).sum();
    let rest = if unexplained == 0 { "every difference is explained".to_string() } else { format!("{} differences aren't explained yet", thousands(unexplained as u32)) };
    format!("Popular crates' own test suites, compiled to JavaScript: {} of {} tests ({:.1}%) over {} crates have the same outcome as native, and {rest} ({SURVEY_DATE}).", thousands(same), thousands(total), same as f64 * 100.0 / total as f64, SURVEY.len())
}

const LIMONITE_WHY: &[(&str, &str)] = &[
    ("Rust's behaviour, kept", "std behaves as documented: a HashMap is Rust's HashMap, a u64 is 64 bits, values drop when Rust says. That's why existing crates run unchanged and pass their own tests."),
    ("Fast where it matters", "Code that has to be fast is marked #\u{2060}[wasm] and compiled to WebAssembly in the same build, callable from the JavaScript side."),
    ("Browser features, explicitly", "limonite-port has types that are the real JS built-ins on the web (Map, fetch, promises, timers) and Rust implementations natively. You choose them; std is never swapped underneath you."),
];

fn Limonite() -> R<Value> {
    let why = fragment(LIMONITE_WHY.iter().map(|(title, text)| view! {
        <div class="card border border-base-300 bg-base-100">
            <div class="card-body">
                <h3 class="card-title text-lg">{*title}</h3>
                <p class="opacity-80">{*text}</p>
            </div>
        </div>
    }).collect::<R<Vec<_>>>()?);
    view! {
        <div>
            <section class="bg-base-200">
                <div class="mx-auto max-w-4xl px-4 py-16 lg:px-8">
                    <h1 class="text-5xl font-bold tracking-tight">"Rust to JavaScript,"<br/><span class="text-primary">"keeping Rust's behaviour."</span></h1>
                    <p class="mt-6 text-lg opacity-80">"Limonite compiles Rust to readable ES modules. Existing crates run unchanged and pass their own tests; code that must be fast goes to WebAssembly in the same build."</p>
                    <div class="mt-8 flex flex-wrap gap-3">
                        <A href={"/limonite/start".to_string()} class={"btn btn-primary".to_string()}>"Get started"</A>
                        <A href={"/limonite/crates".to_string()} class={"btn btn-outline".to_string()}>"Which crates work"</A>
                        <a href={LIMONITE_REPO} class="btn btn-ghost">"GitHub"</a>
                    </div>
                    <p class="mt-6 text-sm opacity-60">"Early and unreleased: nothing is on crates.io yet. Runs on macOS and Linux."</p>
                </div>
            </section>
            <Page>
                <div class="grid gap-4 md:grid-cols-3">{why.clone()}</div>
                <div class="mt-10 rounded-box border border-base-300 p-6">
                    <h2 class="text-2xl font-bold">"Where it stands"</h2>
                    <ul class="mt-4 list-disc space-y-2 pl-6 opacity-90">
                        <li>{survey_line()} " " <A href={"/limonite/crates".to_string()} class={"link link-primary".to_string()}>"Per crate"</A> "."</li>
                        <li>"109 test programs print exactly what their native builds print."</li>
                        <li>"Source maps back to your Rust, and DevTools formatters that show Rust values as Rust."</li>
                    </ul>
                </div>
                <div class="mt-6 rounded-box border border-base-300 p-6">
                    <h2 class="text-xl font-bold">"Another framework?"</h2>
                    <p class="mt-2 opacity-80">"Limonite isn't tied to one framework. " <A href={"/".to_string()} class={"link".to_string()}>"Lazuli"</A> " ports Solid's reactivity to Rust; React's or Vue's could be ported the same way, and run in the browser and natively. If you'd like to see that, or to do it, say so in an issue."</p>
                </div>
            </Page>
        </div>
    }
}

fn LimoniteStart() -> R<Value> {
    view! {
        <Page>
            <h1 class="text-4xl font-bold">"Get started"</h1>
            <p class="mt-4 opacity-80">"Limonite isn't on crates.io yet: you build it from its repository. You need rustup and Node 20 or later, on macOS or Linux."</p>
            <h2 class="mt-10 text-2xl font-bold">"1. The compiler"</h2>
            <p class="mt-2 opacity-80">"Limonite plugs into rustc, so it needs a pinned nightly toolchain of its own. The projects it compiles stay on stable Rust: it picks its toolchain itself."</p>
            <div class="mt-4"><Code text={"git clone https://github.com/lazuli-rs/limonite\ncd limonite\nrustup toolchain install nightly-2026-11-24 --component rust-src rustc-dev llvm-tools\n./build-sysroot.sh            # the backend, then std for it".to_string()}/></div>
            <h2 class="mt-10 text-2xl font-bold">"2. A program"</h2>
            <p class="mt-2 opacity-80">"A small app using anyhow and semver, run under Node. It ends with an error on purpose: an anyhow error returned from main, cause and all."</p>
            <div class="mt-4"><Code text={"cd examples/app\nnode ../../bin/limonite.mjs run".to_string()}/></div>
            <h2 class="mt-10 text-2xl font-bold">"3. Your crate"</h2>
            <p class="mt-2 opacity-80">"In a crate of your own:"</p>
            <div class="mt-4"><Code text={"node <limonite>/bin/limonite.mjs build    # target/js/<bin>.js\nnode <limonite>/bin/limonite.mjs run      # under Node\nnode <limonite>/bin/limonite.mjs test     # its tests, compiled to JS\nnode <limonite>/bin/limonite.mjs size     # what the output is made of".to_string()}/></div>
            <p class="mt-8 opacity-80">"For a UI, " <A href={"/".to_string()} class={"link link-primary".to_string()}>"Lazuli"</A> " builds on Limonite: one app for the browser, the desktop and mobile."</p>
        </Page>
    }
}

/// 13671 -> "13,671"
fn thousands(n: u32) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() { if i > 0 && (s.len() - i) % 3 == 0 { out.push(',') } out.push(c) }
    out
}

/// The entries for one project, as cards
fn entries(project: &str) -> R<Value> {
    let cards = ENTRIES.iter().filter(|e| e.project == project).map(|e| {
        let kind = match e.kind { "drop-in" => "badge badge-primary badge-outline", "port" => "badge badge-secondary", _ => "badge badge-ghost" };
        let replaces = e.replaces.map(|r| format!("{} {r}", if e.kind == "port" { "From" } else { "Stands in for" })).unwrap_or_default();
        view! {
            <div class="card border border-base-300 bg-base-100">
                <div class="card-body gap-2">
                    <div class="flex flex-wrap items-center gap-2">
                        <h3 class="card-title font-mono text-base">{e.name}</h3>
                        <span class={kind}>{e.kind}</span>
                        <span class={if e.on_port { "badge badge-accent badge-outline" } else { "hidden" }}>"on limonite-port"</span>
                    </div>
                    <p class="text-sm opacity-60">{replaces}</p>
                    <p class="opacity-80">{e.what}</p>
                    <div class="card-actions items-center justify-between text-sm">
                        <span class="opacity-60">"by " {e.by}</span>
                        <a class="link link-primary" href={e.link}>"Source"</a>
                    </div>
                </div>
            </div>
        }
    }).collect::<R<Vec<_>>>()?;
    Ok(fragment(cards))
}

fn Ecosystem() -> R<Value> {
    let lazuli = entries("lazuli")?;
    view! {
        <Page>
            <h1 class="text-4xl font-bold">"Ecosystem"</h1>
            <p class="mt-4 opacity-80">"Crates made for Lazuli, and ported to it, the best way: on " <A href={"/limonite/drop-ins".to_string()} class={"link link-primary".to_string()}>"limonite-port"</A> "'s types, so they compile to lean JavaScript in the browser and to plain Rust on the desktop and mobile. Made one, or know of one?"</p>
            <a href={SUGGEST_LAZULI} class="btn btn-primary mt-6">"Suggest a crate"</a>
            <div class="mt-10 grid gap-4 md:grid-cols-2">{lazuli.clone()}</div>
            <p class="mt-10 text-sm opacity-70">"Any crate that compiles with Limonite runs in a Lazuli app: " <A href={"/limonite/crates".to_string()} class={"link".to_string()}>"which popular crates do, test for test"</A> "."</p>
        </Page>
    }
}

/// Limonite's crate survey: the table, each crate linking to its page
fn Crates() -> R<Value> {
    let (same, total) = SURVEY.iter().fold((0u32, 0u32), |(s, t), c| (s + c.same, t + c.native));
    let differ = total - same;
    let unexplained: usize = SURVEY.iter().flat_map(|c| c.groups).filter(|g| g.0 == "unexplained").map(|g| g.2.len()).sum();
    let summary = format!("Popular crates' own test suites, compiled to JavaScript by Limonite and compared test by test with the same tests run natively: {same} of {total} tests ({pct:.1}%) have the same outcome, over {crates} crates. {explained} of the {differ} that differ are explained: threads and unwinding Limonite doesn't emulate, tests that exist only on 64-bit or Unix, a test dependency that doesn't build for the web. Each crate's page lists its own. From the run of {SURVEY_DATE}.", same = thousands(same), total = thousands(total), pct = same as f64 * 100.0 / total as f64, crates = SURVEY.len(), explained = if unexplained == 0 { "All".to_string() } else { thousands(differ - unexplained as u32) }, differ = thousands(differ));
    let rows = fragment(SURVEY.iter().map(|c| {
        let page = format!("/limonite/crates/{}", c.name);
        let (outcome, pct) = match c.problem {
            Some(p) => (p.split(':').next().unwrap_or(p).to_string(), String::new()),
            None => (format!("{} of {}", thousands(c.same), thousands(c.native)), format!("{:.1}%", c.same as f64 * 100.0 / c.native as f64)),
        };
        view! { <tr><td><A href={page} class={"link font-mono".to_string()}><span>{c.name}</span></A></td><td class="opacity-60">{c.version}</td><td class="text-right tabular-nums">{outcome}</td><td class="text-right tabular-nums">{pct}</td></tr> }
    }).collect::<R<Vec<_>>>()?);
    view! {
        <Page>
            <h1 class="text-4xl font-bold">"Crates that work unchanged"</h1>
            <p class="mt-4 opacity-80">{summary.clone()} " " <a class="link link-primary" href={SURVEY_REPORT}>"The full report"</a> "."</p>
            <div class="mt-6 overflow-x-auto">
                <table class="table table-sm">
                    <thead><tr><th>"Crate"</th><th>"Version"</th><th class="text-right">"Same as native"</th><th class="text-right">"Share"</th></tr></thead>
                    <tbody>{rows.clone()}</tbody>
                </table>
            </div>
        </Page>
    }
}

/// Limonite's drop-ins and libraries (data/ecosystem.toml)
fn DropIns() -> R<Value> {
    let limonite = entries("limonite")?;
    view! {
        <Page>
            <h1 class="text-4xl font-bold">"Drop-ins and libraries"</h1>
            <p class="mt-4 opacity-80">"Drop-ins have the same name and API as a crates.io crate and stand in for it in JavaScript builds (Limonite patches them in); the libraries are Limonite's own. Made one, or know of one?"</p>
            <a href={SUGGEST_LIMONITE} class="btn btn-primary mt-6">"Suggest one"</a>
            <div class="mt-10 grid gap-4 md:grid-cols-2">{limonite.clone()}</div>
        </Page>
    }
}

/// One crate of the survey: its outcome, and each differing test, grouped, with why
fn SurveyPage() -> R<Value> {
    view! { <Page>{move || survey_crate(&use_param("crate").unwrap_or_default())}</Page> }
}

fn survey_crate(name: &str) -> R<Value> {
    let Some(c) = SURVEY.iter().find(|c| c.name == name) else {
        return view! { <div><h1 class="text-4xl font-bold">"No such crate"</h1><p class="mt-4 opacity-80">"It isn't one of the survey's."</p><A href={"/limonite/crates".to_string()} class={"btn btn-primary mt-6".to_string()}>"The survey"</A></div> };
    };
    let crates_io = format!("https://crates.io/crates/{}", c.name);
    let headline = match c.problem {
        Some(p) => p.to_string(),
        None => format!("{} of {} tests ({:.1}%) have the same outcome compiled to JavaScript by Limonite as natively.", thousands(c.same), thousands(c.native), c.same as f64 * 100.0 / c.native.max(1) as f64),
    };
    let groups = fragment(c.groups.iter().map(|(category, reason, tests)| {
        let badge = if *category == "unexplained" { "badge badge-error" } else { "badge badge-ghost" };
        let count = format!("{} test{}", tests.len(), if tests.len() == 1 { "" } else { "s" });
        let names = fragment(tests.iter().map(|t| view! { <li class="font-mono text-sm">{*t}</li> }).collect::<R<Vec<_>>>()?);
        view! {
            <div class="mt-4 rounded-box border border-base-300 p-5">
                <div class="flex flex-wrap items-center gap-2"><span class={badge}>{*category}</span><span class="text-sm opacity-60">{count}</span></div>
                <p class="mt-2">{*reason}</p>
                <details class="mt-2"><summary class="cursor-pointer text-sm opacity-70">"The tests"</summary><ul class="mt-2 list-disc space-y-1 pl-6">{names.clone()}</ul></details>
            </div>
        }
    }).collect::<R<Vec<_>>>()?);
    let none = if c.groups.is_empty() && c.problem.is_none() { "Every test has the same outcome." } else { "" };
    view! {
        <div>
            <A href={"/limonite/crates".to_string()} class={"link text-sm opacity-70".to_string()}>"← Crates"</A>
            <h1 class="mt-4 font-mono text-4xl font-bold">{c.name}</h1>
            <p class="mt-1 opacity-60">{format!("version {} · ", c.version)}<a class="link" href={crates_io}>"crates.io"</a></p>
            <p class="mt-6 text-lg">{headline}</p>
            <p class="mt-2 opacity-80">{none}</p>
            {groups}
            <p class="mt-8 text-sm opacity-60">{format!("From the run of {SURVEY_DATE}. ")}<a class="link" href={SURVEY_REPORT}>"The full report"</a></p>
        </div>
    }
}

fn NotFound() -> R<Value> {
    view! {
        <Page>
            <h1 class="text-4xl font-bold">"Not found"</h1>
            <p class="mt-4 opacity-80">"There's no page here."</p>
            <A href={"/".to_string()} class={"btn btn-primary mt-6".to_string()}>"Home"</A>
        </Page>
    }
}

/// (the server) The page for `path` and its status (404 for a path that is none of the site's)
#[cfg(feature = "server")]
pub fn page(path: &str) -> (u16, String) {
    lazuli_router::set_location(path);
    let body = lazuli::render_to_string(app).unwrap_or_else(|e| format!("<pre>render failed: {e:?}</pre>"));
    let path = path.trim_end_matches('/');
    let title = match path {
        "/start" => "Get started · Lazuli".to_string(),
        "/examples" => "Examples · Lazuli".to_string(),
        "/ecosystem" => "Ecosystem · Lazuli".to_string(),
        "/limonite" => "Limonite: Rust to JavaScript, keeping Rust's behaviour".to_string(),
        "/limonite/start" => "Get started · Limonite".to_string(),
        "/limonite/crates" => "Crates that work unchanged · Limonite".to_string(),
        "/limonite/drop-ins" => "Drop-ins and libraries · Limonite".to_string(),
        p if p.starts_with("/limonite/crates/") => format!("{}, compiled to JavaScript · Limonite", &p["/limonite/crates/".len()..]),
        _ => "Lazuli: a Rust UI framework based on Solid".to_string(),
    };
    let description = if path == "/limonite" || path.starts_with("/limonite/") {
        "Limonite compiles Rust to JavaScript, keeping Rust's behaviour: existing crates run unchanged and pass their own tests."
    } else {
        "Lazuli is a Rust UI framework based on Solid 2.0: one app for the browser, the desktop and mobile."
    };
    (lazuli_router::status(), format!(
        "<!doctype html><html lang=en><head><meta charset=utf-8><meta name=viewport content=\"width=device-width, initial-scale=1\"><title>{title}</title>\
         <meta name=description content=\"{description}\">\
         <link rel=stylesheet href=/site.css></head><body><div id=app>{body}</div><script type=module src=/site.js></script></body></html>"))
}
