//! Lazuli: the facade apps depend on (lazuli/README.md). App code builds its view with the [`Renderer`] it is given
//! and is the same for both targets; [`mount`] picks the host: the browser's DOM on the web (`lazuli-web`, compiled
//! by limonite), a Blitz window natively (`lazuli-blitz`).
pub use lazuli_signals as signals;
pub use lazuli_universal as universal;
pub use lazuli_universal::{Renderer, RendererEffectOptions};
pub use port;
pub use port::{Func, Value};
pub use lazuli_macros::{component, is_platform, on, platform, view, Props};
// (so `#[component]`'s `::lazuli::..` paths also work inside this crate: `Show`, `For`)
extern crate self as lazuli;

pub mod data;
pub mod dom;
pub mod flow;
pub mod install;
pub mod platform;
pub mod props;
pub mod signal;
pub mod view;
pub use flow::{Children, Cond, For, ForProps, Item, Props, Show, ShowProps};
pub use signal::{signal, Signal};
pub use view::{Element, Event, HydrationError};

/// Errors: anything thrown, as JS code may throw
pub type R<T> = Result<T, port::Thrown>;

/// The app's stylesheet in a native build (build.rs: what lazuli-cli built, `LAZULI_CSS`; else empty)
#[cfg(not(limonite))]
#[allow(dead_code)] // (a server-only build has no window to style)
pub(crate) const CSS: &str = include_str!(concat!(env!("OUT_DIR"), "/lazuli.css"));

/// An app: its root view (`fn app() -> R<Value> { view! { .. } }`); `view!` builds with the renderer `mount` sets
pub type App = fn() -> R<Value>;

/// Mounts `app`: on the web under `#app` (or `<body>`), for the page's lifetime; natively in a Blitz window, until it
/// is closed (the root is disposed then)
pub fn mount(app: App) {
    #[cfg(limonite)]
    {
        let r = lazuli_web::renderer();
        let root = lazuli_web::element("#app").or_else(|| lazuli_web::element("body")).expect("lazuli::mount: no #app or <body>");
        view::set_renderer(&r);
        let code: lazuli_signals::signals::Accessor = Func::from_rc(std::rc::Rc::new(move || app()));
        // the lazy components the server rendered (render_to_string): loaded before hydrating, so they are there at
        // once, as on the server
        #[cfg(feature = "hydrate")]
        let lazy = lazuli_web::take_lazy_keys(&root);
        // the data the server's render loaded (or, for an installed app, the server's data for this page): the
        // client's first render has it too. Only in an app that loads data (`js:weak`: kept when something else of
        // lazuli::data is used, as lazuli-server's resource does)
        #[allow(improper_ctypes)] // (an limonite intrinsic: no C calls it)
        unsafe extern "C" { #[link_name = "js:weak"] fn weak(f: fn()); }
        unsafe { weak(data::seed_from_page) }
        let go = move || {
            // the page owns the root: its dispose is never called (the browser frees it with the page)
            // (without the `hydrate` feature, a server's page is rendered over)
            let _dispose = if cfg!(feature = "hydrate") && lazuli_web::hydration_start(&root) {
                // a server's page (`render_to_string`): its nodes are adopted, under the same root id the server used;
                // what only the client knows (platform::client) waits until it is done
                platform::set_settled(false);
                view::set_mode(view::Mode::Hydrate);
                let d = r.render_with(&code, &root, Some(String::new()), Value::new(lazuli_web::child_nodes(&root)));
                view::set_mode(view::Mode::Plain);
                lazuli_web::hydration_end();
                platform::set_settled(true);
                d
            } else {
                lazuli_web::clear(&root);
                r.render(&code, &root)
            }.expect("lazuli::mount");
        };
        #[cfg(not(feature = "hydrate"))]
        go();
        #[cfg(feature = "hydrate")]
        if lazy.is_empty() { go() } else { port::spawn_local(async move {
            for key in lazy {
                // (a key with no split point: the component is in this module already, and `lazy!` shows it at once)
                let Some(p) = port::split::preload(&key) else { continue };
                #[allow(improper_ctypes)] // (an intrinsic: no C calls it)
                unsafe extern "C" { #[link_name = "js:= $0 /* split */"] fn as_fn(v: port::web::Js) -> fn() -> R<Value>; }
                let f = port::Promise::from_js_decoded(p, |v| unsafe { as_fn(v) }).await.expect("lazuli::mount: loading a lazy component the server rendered");
                flow::PRELOADED.with(|l| l.borrow_mut().push((key, f)));
            }
            go()
        }) }
    }
    // (natively: a webview draws it when the build says so, `--cfg lazuli_renderer="webview"`, as `lazuli run`
    // builds it; else a Blitz window)
    #[cfg(all(not(limonite), lazuli_renderer = "webview"))]
    lazuli_webview::launch(app, view::set_renderer, CSS);
    #[cfg(all(not(limonite), not(lazuli_renderer = "webview"), not(feature = "blitz")))]
    {
        let _ = app;
        panic!("lazuli::mount: natively an app is shown in a Blitz window (lazuli's `blitz` feature, a default one, on desktop) or by a webview (`--cfg lazuli_renderer=\"webview\"`: `lazuli run`); a server built with only `ssr` renders pages with render_to_string")
    }
    #[cfg(all(not(limonite), not(lazuli_renderer = "webview"), feature = "blitz"))]
    {
        let host = lazuli_blitz::Host::new();
        if !CSS.is_empty() { host.add_style(CSS) }
        let dispose = render_into(&host, app).expect("lazuli::mount");
        lazuli_blitz::launch(host);
        dispose().expect("lazuli::mount: dispose");
    }
}

/// (natively) Renders `app` into a Blitz host without opening a window (tests: `lazuli_blitz::headless`); returns the
/// dispose (natively a root must be disposed)
#[cfg(all(not(limonite), feature = "blitz", not(lazuli_renderer = "webview")))]
pub fn render_into(host: &lazuli_blitz::Host, app: App) -> R<lazuli_signals::core::types::Disposable> {
    let r = lazuli_blitz::render::renderer(host);
    let root = lazuli_blitz::render::node_value(host, host.root());
    view::set_renderer(&r);
    r.render(&Func::from_rc(std::rc::Rc::new(move || app())), &root)
}
#[cfg(all(not(limonite), feature = "blitz", not(lazuli_renderer = "webview")))]
pub use lazuli_blitz as blitz;

/// render, and render again while a render starts loads (waiting for them in between): the last HTML
#[cfg(all(not(limonite), feature = "ssr"))]
async fn render_rounds(app: App) -> R<String> {
    data::reset();
    let mut html = render_to_string(app)?;
    for _ in 0..8 {
        let pending = data::take_pending();
        if pending.is_empty() { break }
        for (key, load) in pending { let v = load.await; data::put(&key, v) }
        html = render_to_string(app)?;
    }
    Ok(html)
}

/// (natively, feature `ssr`) The data the page at the current location shows, without its HTML: what an installed
/// app's service worker asks a server for (`x-lazuli-data`), and puts in the app's page it already has. The same
/// text as a rendered page carries (`render_to_string_async`).
#[cfg(all(not(limonite), feature = "ssr"))]
pub async fn render_data_async(app: App) -> R<String> {
    render_rounds(app).await?;
    Ok(data::page_text())
}

/// (natively, feature `ssr`) Renders `app` to HTML with the data it loads (lazuli-server's `resource`): renders,
/// waits for the loads the render started, and renders again with them (a few times, for data that needs other data
/// first); the page carries what it loaded, for its client. A new page each time: nothing loaded carries over.
#[cfg(all(not(limonite), feature = "ssr"))]
pub async fn render_to_string_async(app: App) -> R<String> {
    let mut html = render_rounds(app).await?;
    let text = data::page_text();
    if !text.is_empty() { html += &format!("<script type=\"text/plain\" id=\"lazuli-data\">{text}</script>") }
    Ok(html)
}

/// (natively, feature `ssr`) Renders `app` to HTML: what the browser shows before any script runs. With the hydration
/// keys and region markers the client needs: [`mount`] in the browser then adopts these nodes (put the HTML inside
/// the page's `#app`).
#[cfg(all(not(limonite), feature = "ssr"))]
pub fn render_to_string(app: App) -> R<String> {
    let (r, root) = lazuli_ssr::renderer();
    view::set_renderer(&r);
    view::set_mode(view::Mode::Server);
    flow::RENDERED.with(|r| r.borrow_mut().clear());
    // (the root id the client hydrates under)
    let dispose = r.render_with(&Func::from_rc(std::rc::Rc::new(move || app())), &root, Some(String::new()), Value::undefined());
    view::set_mode(view::Mode::Plain);
    let dispose = dispose?;
    let mut html = lazuli_ssr::html(&root);
    // the lazy components this page shows: its client loads them before hydrating (lazuli_web::take_lazy_keys)
    let lazy = flow::RENDERED.with(|r| r.borrow_mut().drain(..).collect::<Vec<_>>());
    if !lazy.is_empty() { html += &format!("<script type=\"text/plain\" id=\"lazuli-lazy\">{}</script>", lazy.join("\n")) }
    dispose()?;
    // (what the render queued: refs, cleanups)
    let _ = port::run_ready();
    Ok(html)
}
