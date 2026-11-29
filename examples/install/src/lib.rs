//! An app that can be installed in the browser (lazuli::install): a page and a widget gated on it, and a page only
//! the native app has. The layout (header, nav, sidebar) is there on every page; what is gated shows the app's own
//! prompt in its place until the app is installed. And a page only handhelds have (an app-defined platform,
//! Cargo.toml): elsewhere there is no link to it, no route and no code, and its URL is not found.
#![allow(non_snake_case)]
use lazuli::install::{enable_install, state, Install};
use lazuli::platform::{os, permission, supports, Capability};
use lazuli::{installed, lazy, native_only, platform, view, Value, R};
use lazuli_router::routes;
use lazuli_router::types::RouteSectionProps;

fn Home() -> R<Value> {
    view! {
        <section>
            <h2>"Home"</h2>
            <p>"Welcome."</p>
            // (what only the client knows: unknown on the server and while hydrating, then this device's)
            <p class="os">{move || ["Running on ", os().name, ", location ", match permission(Capability::Location) { lazuli::platform::Permission::Granted => "allowed", lazuli::platform::Permission::Denied => "refused", lazuli::platform::Permission::Prompt => "not asked", lazuli::platform::Permission::Unsupported => "unavailable" }].concat()}</p>
            {installed!(Chart, fallback = ChartLocked)}
        </section>
    }
}
/// (installed only: a chunk of its own, fetched once installed)
fn Chart() -> R<Value> { view! { <div class="chart">"MARKER_CHART: a chart of this week"</div> } }
fn ChartLocked() -> R<Value> {
    view! { <div class="chart locked">"Charts come with the installed app. " <button class="install-small" on:click={|_| enable_install()}>"Install"</button></div> }
}
fn Editor() -> R<Value> { view! { <section><h2>"Editor"</h2><p>"MARKER_EDITOR: edit away"</p></section> } }
fn NeedsInstall() -> R<Value> {
    view! {
        <section class="needs-install">
            <h2>"The editor needs the app installed"</h2>
            <p>{move || match state() {
                Install::NotInstalled { bytes: Some(b), .. } => ["Installing downloads ", &(b / 1024).to_string(), " KB, once."].concat(),
                Install::Installing { done, total } if total > 0 => ["Installing: ", &(done * 100 / total).to_string(), "%"].concat(),
                Install::NotInstalled { error: Some(e), .. } => ["Installing failed: ", &e].concat(),
                _ => "Installing keeps the app in this browser.".to_string(),
            }}</p>
            <button class="install-now" on:click={|_| enable_install()}>"Install the app"</button>
            <a class="get-app" href="https://example.com/app">"Or get the desktop app"</a>
        </section>
    }
}
/// (only the native app: not in the web build at all)
#[platform("native")]
fn FolderSync() -> R<Value> { view! { <section><h2>"Folder sync"</h2><p>"MARKER_NATIVE_ONLY: syncing"</p></section> } }
/// (where the device has Bluetooth: a chunk of its own on the web, loaded only there)
fn Devices() -> R<Value> { view! { <section><h2>"Devices"</h2><p>"MARKER_DEVICES: nearby devices"</p></section> } }
fn NoBluetooth() -> R<Value> { view! { <section class="no-bluetooth"><h2>"No Bluetooth here"</h2><p>"This browser or device cannot use Bluetooth."</p></section> } }
/// (handhelds only: compiled nowhere else)
#[platform("handheld")]
fn Scanner() -> R<Value> { view! { <section><h2>"Scanner"</h2><p>"MARKER_SCANNER: point at a code"</p></section> } }
fn NotFound() -> R<Value> { view! { <section><h2>"Not found"</h2></section> } }
fn GetTheApp() -> R<Value> {
    view! { <section class="get-the-app"><h2>"Folder sync is in the desktop app"</h2><a href="https://example.com/app">"Get the app"</a></section> }
}

fn status() -> String {
    match state() {
        Install::Unavailable => "this browser cannot install".into(),
        Install::NotInstalled { .. } => "not installed".into(),
        Install::Installing { .. } => "installing".into(),
        Install::Installed { update: false } => "installed".into(),
        Install::Installed { update: true } => "installed (an update waits)".into(),
    }
}

/// The layout (header, nav, sidebar), on every page; the matched route in its content
fn Layout(props: &RouteSectionProps) -> R<Value> {
    let page = props.children.clone();
    view! {
        <div class="app">
            <header><span class="status">{status}</span></header>
            <nav><a href={paths::root()}>"Home"</a> <a href={paths::editor()}>"Editor"</a> <a href={paths::sync()}>"Folder sync"</a> <a href={paths::devices()}>"Devices"</a> <a href="/scanner" platform="handheld">"Scanner"</a></nav>
            <aside class="sidebar">"Sidebar"</aside>
            <main class="content">{page}</main>
        </div>
    }
}

routes! {
    Layout {
        "/" => Home,
        "/editor" => installed!(Editor, fallback = NeedsInstall),
        "/sync" => native_only!(FolderSync, fallback = GetTheApp),
        #[when(|| supports(Capability::Bluetooth))] #[fallback(NoBluetooth)] "/devices" => lazy!(Devices),
        #[platform("handheld")] "/scanner" => Scanner,
        #[not_found] "/*rest" => NotFound,
    }
}

pub fn app() -> R<Value> { view! { <Router/> } }

/// (the server) Only the data the page for `path` shows, and its status (an installed app's service worker asks:
/// `x-lazuli-data`). This app's pages load none, so it is empty; the render finds the route, for the status.
#[cfg(feature = "server")]
pub fn page_data(path: &str) -> (u16, String) {
    lazuli_router::app::set_request_url(path);
    let _ = lazuli::render_to_string(app);
    (lazuli_router::app::status_of(path).unwrap_or(500), String::new())
}
/// (the server) The page for `path` and its HTTP status, or (`empty`) the app's page without content: what the
/// installed app's service worker answers navigations with
#[cfg(feature = "server")]
pub fn page(path: &str, empty: bool) -> (u16, String) {
    let (status, body) = if empty { (200, String::new()) } else {
        lazuli_router::app::set_request_url(path);
        let body = lazuli::render_to_string(app).unwrap_or_else(|e| format!("<pre>render failed: {e:?}</pre>"));
        (lazuli_router::app::status_of(path).unwrap_or(500), body)
    };
    (status, format!("<!doctype html><html><head><meta charset=utf-8><title>Lazuli install</title></head><body><div id=app>{body}</div><script type=module src=/install.js></script></body></html>"))
}
