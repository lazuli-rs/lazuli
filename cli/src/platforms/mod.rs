//! `lazuli run --platform P`: the app built natively for P and started there, its view drawn by a webview (wry:
//! lazuli's `webview` renderer). One file per platform:
//!
//! * `macos.rs`: this Mac (a window);
//! * `ios.rs`: the iOS simulator (an `.app` bundle);
//! * `android.rs`: the Android emulator (an APK).
//!
//! Each gets the app's folder and whether it is a release build, builds, installs and starts it, and returns when it
//! has started (or why it could not).
use std::path::Path;

pub mod android;
pub mod ios;
pub mod macos;

/// What a platform's `run` gets
pub struct Target<'a> {
    /// the app's folder (its Cargo.toml)
    pub dir: &'a Path,
    /// its package name
    pub name: &'a str,
    /// its client binary (the one that calls `lazuli::mount`)
    pub bin: &'a str,
    /// cargo's target directory for it
    pub target: &'a Path,
    pub release: bool,
    /// what draws it: `webview` (wry: the platform's webview) or `blitz`
    pub renderer: &'a str,
    /// the app's stylesheet for the platform (css.rs), when it has one: the build compiles it in (`LAZULI_CSS`)
    pub css: Option<&'a Path>,
    /// what the app may ask the user for (permissions.rs): written into the package's manifest
    pub permissions: &'a crate::permissions::Permissions,
    /// the links that open the app (deep_links.rs): written into the package's manifest
    pub deep_links: &'a crate::deep_links::DeepLinks,
}

/// The environment of the app's native build: its stylesheet (lazuli's build.rs reads `LAZULI_CSS`; empty: none)
pub fn css_env(t: &Target) -> std::ffi::OsString { t.css.map(|p| p.as_os_str().to_owned()).unwrap_or_default() }

/// The rustc flags of the app's native build for `platform` (CARGO_ENCODED_RUSTFLAGS: separated by \x1f): the
/// platform (lazuli's `platform="..."`, `#[platform(..)]`) and the renderer (`--cfg lazuli_renderer="webview"` puts
/// lazuli-webview in the build and leaves Blitz out, whatever the app's features say; `blitz`, Blitz). The app's own
/// features stay as they are.
pub fn rustflags(platform: &str, renderer: &str) -> String {
    ["--cfg=lazuli_set".to_string(), format!("--cfg=lazuli_platform=\"{platform}\""), format!("--cfg=lazuli_renderer=\"{renderer}\"")].join("\x1f")
}

pub fn run(platform: &str, t: &Target) -> Result<(), String> {
    if !matches!(t.renderer, "webview" | "blitz") { return Err(format!("no renderer `{}` (there are: webview, blitz)", t.renderer)) }
    let links = !t.deep_links.schemes.is_empty() || !t.deep_links.hosts.is_empty();
    if links && t.renderer == "blitz" && platform != "macos" {
        return Err("[package.metadata.lazuli.deep-links]: a link that opens the app reaches it through the webview renderer for now (Blitz's window reports no opened URLs): run with `--renderer webview`".into());
    }
    if links && platform == "macos" {
        eprintln!("lazuli: deep links aren't registered on macOS yet: `lazuli run --platform macos` runs the binary unbundled, with no Info.plist (ROADMAP)");
    }
    match platform {
        "macos" => macos::run(t),
        "ios" => ios::run(t),
        "android" => android::run(t),
        p => Err(format!("no platform `{p}` (there are: macos, ios, android)")),
    }
}
