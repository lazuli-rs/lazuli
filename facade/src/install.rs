//! The app installed in this browser: every file it loads cached by a service worker (lazuli-cli's `sw.js`), so a
//! typed URL is answered from the cache and what is gated behind installing (`installed!`) is there. Not the same as
//! installing a PWA with a manifest; and separate from whether the network is there.
//!
//! * [`state`]: where installing stands (a signal: read it in a view and the view follows it);
//! * [`enable_install`]: starts it (the user asked); [`apply_update`]: switches to a new version that waits;
//! * `installed!(Feature, fallback = Prompt)`: a view gated on it (crate root). (`native_only!` and `on!` are by
//!   platform, decided when the app is compiled.)
//!
//! Natively the app is all there: a Blitz app is installed, and a server's render is not (it renders what a browser
//! that has not installed sees, which the client then hydrates).
use crate::signal::Signal;
use port::Value;

type R<T> = Result<T, port::Thrown>;

/// Where installing stands
#[derive(Clone, PartialEq, Debug)]
pub enum Install {
    /// this browser cannot (no service workers: an insecure page, an old browser)
    Unavailable,
    /// not installed; `bytes`: what installing downloads, once known; `error`: why the last try failed
    NotInstalled { bytes: Option<u64>, error: Option<String> },
    /// downloading: `done` of `total` bytes
    Installing { done: u64, total: u64 },
    /// installed; `update`: a newer version is downloaded and waits (`apply_update` switches to it)
    Installed { update: bool },
}
impl Install {
    pub fn is_installed(&self) -> bool { matches!(self, Install::Installed { .. }) }
}

port::thread_local! { static STATE: std::cell::OnceCell<Signal<Install>> = const { std::cell::OnceCell::new() }; }

/// The state's signal: one per thread, made outside any owner (it lasts as long as the page)
#[cfg_attr(not(limonite), allow(dead_code))]
fn signal() -> Signal<Install> {
    STATE.with(|c| *c.get_or_init(|| {
        let s = lazuli_signals::core::core::runWithOwner(None, || Ok(crate::signal(initial()))).expect("lazuli: the install state");
        #[cfg(limonite)]
        watch(s);
        s
    }))
}

#[cfg(limonite)]
fn initial() -> Install {
    match lazuli_web::install_state() { 0 => Install::Unavailable, 2 => Install::Installed { update: false }, _ => Install::NotInstalled { bytes: None, error: None } }
}
#[cfg(not(limonite))]
fn initial() -> Install { Install::Installed { update: false } }

/// What the service worker says, into the signal
#[cfg(limonite)]
fn watch(s: Signal<Install>) {
    if s.get() == Install::Unavailable { return }
    if let Install::NotInstalled { .. } = s.get() {
        lazuli_web::install_bytes(move |b| if let Install::NotInstalled { error, .. } = s.get() { s.set(Install::NotInstalled { bytes: (b >= 0.0).then_some(b as u64), error }) });
    }
    lazuli_web::install_listen(move |kind, done, total, message| on_message(s, kind, done, total, message));
}
#[cfg(limonite)]
fn on_message(s: Signal<Install>, kind: &str, done: f64, total: f64, message: &str) {
    let now = s.get();
    // (an installed app's next version downloads in the background: only its being ready matters)
    if now.is_installed() {
        if kind == "update" { s.set(Install::Installed { update: true }) }
        return;
    }
    match kind {
        "progress" => s.set(Install::Installing { done: done as u64, total: total as u64 }),
        "installed" => s.set(Install::Installed { update: false }),
        "failed" => s.set(Install::NotInstalled { bytes: if let Install::NotInstalled { bytes, .. } = now { bytes } else { None }, error: Some(message.to_string()) }),
        _ => {}
    }
}

/// Where installing stands; inside a view or computation, also a dependency
pub fn state() -> Install {
    if crate::view::rendering_for_server() { return Install::NotInstalled { bytes: None, error: None } }
    #[cfg(limonite)]
    { signal().get() }
    #[cfg(not(limonite))]
    { initial() }
}
/// Whether the app is installed (see [`state`])
pub fn is_installed() -> bool { state().is_installed() }

/// Starts installing (registers the service worker; [`state`] follows the download)
pub fn enable_install() {
    #[cfg(limonite)]
    {
        let s = signal();
        if !matches!(s.get(), Install::NotInstalled { .. }) { return }
        s.set(Install::Installing { done: 0, total: 0 });
        lazuli_web::install_start(move |kind, done, total, message| on_message(s, kind, done, total, message));
    }
}
/// Switches to the newer version that waits (the page reloads with it)
pub fn apply_update() {
    #[cfg(limonite)]
    lazuli_web::install_update();
}

// ---- the gates (`installed!`, `native_only!`): views that show a feature or its fallback

fn thunk(f: impl Fn() -> R<Value> + 'static) -> Value { Value::new::<lazuli_signals::signals::Accessor>(port::Func::from_rc(std::rc::Rc::new(f))) }

/// `installed!`: the feature (a `lazy!` component on the web: its chunk is fetched only once installed) while the app is
/// installed, else the fallback; it follows [`state`]
pub fn gate(feature: crate::Children, fallback: fn() -> R<Value>) -> crate::Children {
    std::rc::Rc::new(move || { let f = feature.clone(); Ok(thunk(move || if is_installed() { f() } else { crate::flow::component(fallback) })) })
}
/// What `installed!(Feature)` shows when no fallback is given: a line and a button
pub fn default_fallback() -> R<Value> {
    crate::view! {
        <div class="lazuli-install">
            <p>{move || match state() {
                Install::Installing { done, total } if total > 0 => ["Installing… ", &(done * 100 / total).to_string(), "%"].concat(),
                Install::Installing { .. } => "Installing…".to_string(),
                Install::Unavailable => "This needs the app installed, which this browser cannot do.".to_string(),
                Install::NotInstalled { error: Some(e), .. } => ["Installing failed: ", &e].concat(),
                _ => "This needs the app installed in this browser.".to_string(),
            }}</p>
            <button on:click={|_| enable_install()}>"Install"</button>
        </div>
    }
}
