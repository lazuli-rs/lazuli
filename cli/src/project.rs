//! The app being built: read from `cargo metadata`. Conventions (as the examples use them):
//! * the client is the package's binary, built by default (feature `app` when it has one): the browser's script by
//!   limonite, a Blitz window by cargo;
//! * a server, when there is one, is a binary that needs the feature `server`, built with only that feature. It
//!   takes `--port N` and `--assets DIR` (the client's files) and prints `listening on http://..` when ready;
//! * `#[wasm]` functions: the package depends on `limonite-wasm`.
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

pub struct Project {
    pub name: String,
    pub dir: PathBuf,
    /// cargo's target directory for the package (limonite writes `target/js` under it)
    pub target: PathBuf,
    /// the client's binary (its script is `<name>.js`)
    pub client_bin: String,
    /// the server's binary, when the package has one
    pub server_bin: Option<String>,
    pub wasm: bool,
    /// lazuli's `hydrate` feature in the client's default build
    pub hydrates: bool,
    /// the folders of the app and of the crates it uses from paths (Lazuli's, the app's own): what `--watch` watches
    pub sources: Vec<PathBuf>,
    /// its stylesheet's settings (css.rs), when it has some
    pub css: Option<crate::css::Config>,
    /// the pages a static build fetches besides those linked from `/` (`[package.metadata.lazuli.static] routes`)
    pub static_routes: Vec<String>,
    /// what the app may ask the user for (`[package.metadata.lazuli.permissions]`, permissions.rs)
    pub permissions: crate::permissions::Permissions,
    /// the links that open the app (`[package.metadata.lazuli.deep-links]`, deep_links.rs)
    pub deep_links: crate::deep_links::DeepLinks,
}

pub fn load(dir: &Path) -> Result<Project, String> {
    let out = Command::new("cargo").args(["metadata", "--format-version", "1"]).current_dir(dir).output().map_err(|e| format!("cannot run cargo: {e}"))?;
    if !out.status.success() { return Err(format!("cargo metadata failed:\n{}", String::from_utf8_lossy(&out.stderr))) }
    let meta: Value = serde_json::from_slice(&out.stdout).map_err(|e| format!("cargo metadata: {e}"))?;
    let manifest = dir.join("Cargo.toml").canonicalize().map_err(|_| format!("no Cargo.toml in {}", dir.display()))?;
    let pkgs = meta["packages"].as_array().cloned().unwrap_or_default();
    let pkg = pkgs.iter().find(|p| p["manifest_path"].as_str().map(PathBuf::from).and_then(|p| p.canonicalize().ok()) == Some(manifest.clone()))
        .ok_or("this folder's Cargo.toml is not a package (a workspace root?): run lazuli in the app's own folder")?;
    let name = pkg["name"].as_str().unwrap_or_default().to_string();
    let features = &pkg["features"];
    let bins: Vec<&Value> = pkg["targets"].as_array().map(|t| t.iter().filter(|t| t["kind"].as_array().is_some_and(|k| k.iter().any(|k| k == "bin"))).collect()).unwrap_or_default();
    let needs = |b: &Value, f: &str| b["required-features"].as_array().is_some_and(|r| r.iter().any(|x| x == f));
    let server_bin = bins.iter().find(|b| needs(b, "server")).map(|b| b["name"].as_str().unwrap_or_default().to_string());
    let client = bins.iter().filter(|b| !needs(b, "server")).map(|b| b["name"].as_str().unwrap_or_default().to_string()).collect::<Vec<_>>();
    let client_bin = client.iter().find(|b| **b == name).or(client.first()).cloned().ok_or("the package has no client binary (src/main.rs calling lazuli::mount)")?;
    let wasm = meta["resolve"]["nodes"].as_array().is_some_and(|n| n.iter().any(|n| n["id"].as_str().is_some_and(|id| id.contains("limonite-wasm"))));
    let hydrates = enabled(features, "default").iter().any(|f| f == "lazuli/hydrate");
    // (a package from a path has no `source`; its folder is its manifest's)
    let used: Vec<String> = meta["resolve"]["nodes"].as_array().map(|n| n.iter().filter_map(|n| n["id"].as_str().map(String::from)).collect()).unwrap_or_default();
    let sources = pkgs.iter().filter(|p| p["source"].is_null() && p["id"].as_str().is_some_and(|id| used.iter().any(|u| u == id)))
        .filter_map(|p| p["manifest_path"].as_str().and_then(|m| Path::new(m).parent().map(Path::to_path_buf))).collect();
    let css = crate::css::config(&meta, pkg)?;
    let permissions = crate::permissions::Permissions::from_metadata(pkg)?;
    let deep_links = crate::deep_links::DeepLinks::from_metadata(pkg)?;
    let static_routes = pkg["metadata"]["lazuli"]["static"]["routes"].as_array().map(|a| a.iter().filter_map(|r| r.as_str().map(String::from)).collect()).unwrap_or_default();
    Ok(Project { name, dir: dir.to_path_buf(), target: PathBuf::from(meta["target_directory"].as_str().unwrap_or("target")), client_bin, server_bin, wasm, hydrates, sources, css, static_routes, permissions, deep_links })
}

/// what a feature turns on, all the way down (`default` -> `app` -> `lazuli/hydrate`)
fn enabled(features: &Value, start: &str) -> Vec<String> {
    let (mut seen, mut todo) = (vec![], vec![start.to_string()]);
    while let Some(f) = todo.pop() {
        if seen.contains(&f) { continue }
        if let Some(list) = features[&f].as_array() { todo.extend(list.iter().filter_map(|x| x.as_str().map(String::from))) }
        seen.push(f);
    }
    seen
}
