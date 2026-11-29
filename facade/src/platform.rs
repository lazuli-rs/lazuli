//! What this device can do, decided when the app runs (platforms, decided when it is compiled, are `platform="..."`,
//! `#[platform(..)]`, `on!`):
//!
//! * [`supports`]: whether a capability is there (on the web, the browser's own feature: `navigator.bluetooth`, ...;
//!   natively, whether the app has it: a plugin [`provide`]s it);
//! * [`permission`]: whether the app may use it (granted, denied, not asked yet), a signal; [`request`] asks;
//! * [`os`]: the OS and its version (natively exact; on the web what the browser says, so no version);
//! * [`client`]: any condition the browser may answer differently from the server.
//!
//! Each is false (or unknown) on a server and while the client hydrates a server's page, so the client adopts the
//! page the server rendered (its fallbacks); once hydrated, the client's own answers take over and what they change
//! changes. Use them in `<Show when=..>`, a route's `when`, a view's text.
//!
//! The capabilities' names are Dioxus's `[permissions]` keys where it has one (location, camera, microphone,
//! notifications, bluetooth, nfc, contacts, motion, biometrics), so declaring a permission and checking for it use
//! one word.
use crate::signal::Signal;

/// A thing a device may be able to do
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Capability { Location, Camera, Microphone, Notifications, Bluetooth, Nfc, Usb, Serial, Hid, Clipboard, Share, FileSystem, Contacts, Motion, Biometrics }
impl Capability {
    /// its name (Dioxus's `[permissions]` key where there is one)
    pub fn name(self) -> &'static str {
        match self {
            Capability::Location => "location", Capability::Camera => "camera", Capability::Microphone => "microphone",
            Capability::Notifications => "notifications", Capability::Bluetooth => "bluetooth", Capability::Nfc => "nfc",
            Capability::Usb => "usb", Capability::Serial => "serial", Capability::Hid => "hid", Capability::Clipboard => "clipboard",
            Capability::Share => "share", Capability::FileSystem => "file_system", Capability::Contacts => "contacts",
            Capability::Motion => "motion", Capability::Biometrics => "biometrics",
        }
    }
    /// (the web) its name in the browser's Permissions API, where it has one
    #[cfg_attr(not(limonite), allow(dead_code))]
    fn web_permission(self) -> Option<&'static str> {
        match self { Capability::Location => Some("geolocation"), Capability::Notifications => Some("notifications"), Capability::Camera => Some("camera"), Capability::Microphone => Some("microphone"), _ => None }
    }
}

/// Whether the app may use a capability
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Permission {
    /// the device cannot do it (or, on a server and while hydrating, nobody knows yet)
    Unsupported,
    /// not asked yet (or the browser cannot say): [`request`] asks
    Prompt,
    Granted,
    Denied,
}

// ---- after hydration: the client's own answers

port::thread_local! { static SETTLED: std::cell::OnceCell<Signal<bool>> = const { std::cell::OnceCell::new() }; }
/// whether the client's answers count: false while it hydrates a server's page (one signal per thread, outside any owner)
fn settled() -> Signal<bool> {
    SETTLED.with(|c| *c.get_or_init(|| lazuli_signals::core::core::runWithOwner(None, || Ok(crate::signal(true))).expect("lazuli: platform state")))
}
/// (mount) hydrating starts (`false`) or is done (`true`)
#[cfg_attr(not(limonite), allow(dead_code))]
pub(crate) fn set_settled(v: bool) { let s = settled(); if s.get() != v { s.set(v) } }

/// `f()`, on the client once it has hydrated; `false` on a server and while hydrating (a condition the browser may
/// answer differently from the server: the server's page has its fallback, and the client's answer follows). Inside a
/// view, also a dependency: it is asked again when hydrating ends.
pub fn client(f: impl FnOnce() -> bool) -> bool {
    if crate::view::rendering_for_server() { return false }
    if !settled().get() { return false }
    f()
}

// ---- capabilities

port::thread_local! { static PROVIDED: std::cell::RefCell<Vec<Capability>> = const { std::cell::RefCell::new(Vec::new()) }; }
/// (natively) The app has this capability: a plugin's start-up says so (on the web the browser answers)
pub fn provide(c: Capability) { PROVIDED.with(|p| { let mut p = p.borrow_mut(); if !p.contains(&c) { p.push(c) } }) }

/// Whether this device can do it (see the module's documentation)
pub fn supports(c: Capability) -> bool {
    client(|| {
        #[cfg(limonite)]
        { lazuli_web::capability(c.name()) }
        #[cfg(not(limonite))]
        { PROVIDED.with(|p| p.borrow().contains(&c)) }
    })
}

port::thread_local! { static PERMS: std::cell::RefCell<Vec<(Capability, Signal<Permission>)>> = const { std::cell::RefCell::new(Vec::new()) }; }
/// a capability's permission signal: made the first time it is asked for, outside any owner
fn perm_signal(c: Capability) -> Signal<Permission> {
    if let Some(s) = PERMS.with(|p| p.borrow().iter().find(|e| e.0 == c).map(|e| e.1)) { return s }
    let first = {
        #[cfg(limonite)]
        { if lazuli_web::capability(c.name()) { Permission::Prompt } else { Permission::Unsupported } }
        #[cfg(not(limonite))]
        { if PROVIDED.with(|p| p.borrow().contains(&c)) { Permission::Granted } else { Permission::Unsupported } }
    };
    let s = lazuli_signals::core::core::runWithOwner(None, || Ok(crate::signal(first))).expect("lazuli: permission state");
    PERMS.with(|p| p.borrow_mut().push((c, s)));
    #[cfg(limonite)]
    if first != Permission::Unsupported { if let Some(n) = c.web_permission() { lazuli_web::permission_watch(n, move |st| { if let Some(p) = from_web(st) { s.set(p) } }) } }
    s
}
#[cfg(limonite)]
fn from_web(s: &str) -> Option<Permission> { match s { "granted" => Some(Permission::Granted), "denied" => Some(Permission::Denied), "prompt" => Some(Permission::Prompt), _ => None } }

/// Whether the app may use a capability (a signal: a view follows it); `Unsupported` on a server and while hydrating
pub fn permission(c: Capability) -> Permission {
    if !client(|| true) { return Permission::Unsupported }
    perm_signal(c).get()
}
/// (natively) A plugin sets a capability's permission (what the OS answered)
pub fn set_permission(c: Capability, p: Permission) { perm_signal(c).set(p) }
/// Asks the user for a capability's permission, where the platform asks by using it (on the web: location,
/// notifications, camera, microphone; others are the plugin's to ask); [`permission`] follows the answer
pub fn request(c: Capability) {
    #[cfg(limonite)]
    {
        let s = perm_signal(c);
        if let Some(n) = c.web_permission() { lazuli_web::permission_ask(n, move |st| { if let Some(p) = from_web(st) { s.set(p) } }) }
    }
    #[cfg(not(limonite))]
    let _ = c;
}

// ---- the OS

/// The OS the app runs on: `name` is `macos`, `windows`, `linux`, `android`, `ios`, or `unknown`; `version`
/// (major, minor, patch) where it is known (natively; not on the web, where browsers no longer say)
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Os { pub name: &'static str, pub version: Option<(u32, u32, u32)> }
impl Os {
    /// whether it is at least `major.minor` (false when the version is not known)
    pub fn is_at_least(&self, major: u32, minor: u32) -> bool { self.version.is_some_and(|(a, b, _)| (a, b) >= (major, minor)) }
}
/// The OS (see [`Os`]); `unknown` on a server and while hydrating (see [`client`])
pub fn os() -> Os {
    let unknown = Os { name: "unknown", version: None };
    if !client(|| true) { return unknown }
    #[cfg(limonite)]
    {
        let t = lazuli_web::os_hint();
        let name = if t.contains("iPhone") || t.contains("iPad") || t.contains("iOS") { "ios" } else if t.contains("Android") { "android" } else if t.contains("Mac") { "macos" } else if t.contains("Win") { "windows" } else if t.contains("Linux") { "linux" } else { "unknown" };
        Os { name, version: None }
    }
    #[cfg(not(limonite))]
    {
        let i = os_info::get();
        let name = match i.os_type() { os_info::Type::Macos => "macos", os_info::Type::Windows => "windows", os_info::Type::Android => "android", os_info::Type::Ios => "ios", t if format!("{t:?}") != "Unknown" => "linux", _ => "unknown" };
        let version = match i.version() { os_info::Version::Semantic(a, b, c) => Some((*a as u32, *b as u32, *c as u32)), _ => None };
        Os { name, version }
    }
}
