//! The app's stylesheet: Tailwind CSS, when the app's Cargo.toml asks for it, built for each platform.
//!
//! ```toml
//! [package.metadata.lazuli.css]      # or [workspace.metadata.lazuli.css], for every app of a workspace
//! tailwind = "4.3.5"                 # the Tailwind CSS version: exact
//! entry = "app.css"                  # the app's CSS (`@import "tailwindcss";` and its own); without it, Tailwind's alone
//! # entry = { default = "app.css", ios = "ios.css" }   # a platform's own entry (it imports the shared one)
//! plugins = { daisyui = "5.8.3" }    # Tailwind plugins lazuli fetches, at exact versions: listed, included
//! ```
//!
//! * Tailwind: its standalone executable (no Node), downloaded once for this machine into lazuli's cache, checked
//!   against the release's `sha256sums.txt`, and recorded in `lazuli.lock` beside the workspace's `Cargo.lock`
//!   (commit it): a download that differs from what the lock says is refused.
//! * A plugin (daisyUI): its release files, downloaded once into the cache, checked against the checksums GitHub
//!   lists for them, recorded in `lazuli.lock`, and laid out as a package Tailwind finds by name (`NODE_PATH`), so the
//!   app's CSS says `@plugin "daisyui" { .. }` and `@plugin "daisyui/theme" { .. }` as daisyUI's docs do. A listed
//!   plugin the app's CSS does not name is added (`@plugin "daisyui";`).
//! * What Tailwind reads, generated in `<target>/lazuli/css/<platform>/` (nothing in the app's folders): the entry, an
//!   `@source` for each crate of the app's workspace (its `src`) and each crate that says it has classes
//!   (`[package.metadata.lazuli.css] sources = ["src"]`: a component library), and a variant per platform name the
//!   build is for (`ios:pb-10`: `ios`, `mobile`, `native`, and the app's own names). A variant of another platform is
//!   not defined, so Tailwind makes nothing of it.
//! * The browser's build: `<client>.css` beside `<client>.js` (the default page links it; a server's page links
//!   `/<client>.css` itself). A native build: compiled in (`LAZULI_CSS`, lazuli's build.rs).
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The app's `css` settings
#[derive(Clone, Debug)]
pub struct Config {
    pub tailwind: String,
    /// the entry per platform name (`default`: the others'), absolute
    pub entries: Vec<(String, PathBuf)>,
    /// the folders Tailwind scans for class names
    pub sources: Vec<PathBuf>,
    /// the plugins lazuli fetches: name, exact version
    pub plugins: Vec<(String, String)>,
    /// the app's own platform names (`[package.metadata.lazuli.platforms]`): name, expression
    pub own: Vec<(String, String)>,
    /// where `lazuli.lock` is (the workspace's root)
    pub lock: PathBuf,
}

/// The settings from `cargo metadata` (the app's package, else its workspace), or none when the app has no `css`
pub fn config(meta: &Value, pkg: &Value) -> Result<Option<Config>, String> {
    let root = PathBuf::from(meta["workspace_root"].as_str().unwrap_or("."));
    let pkg_dir = pkg["manifest_path"].as_str().and_then(|m| Path::new(m).parent()).map(Path::to_path_buf).unwrap_or_default();
    let (css, base) = match (&pkg["metadata"]["lazuli"]["css"], &meta["metadata"]["lazuli"]["css"]) {
        (c, _) if c.is_object() => (c, pkg_dir.clone()),
        (_, c) if c.is_object() => (c, root.clone()),
        _ => return Ok(None),
    };
    let tailwind = css["tailwind"].as_str().ok_or("[metadata.lazuli.css] needs `tailwind = \"<version>\"` (e.g. \"4.3.5\")")?.to_string();
    if tailwind.is_empty() || !tailwind.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return Err(format!("[metadata.lazuli.css] tailwind = \"{tailwind}\": an exact version, like \"4.3.5\""));
    }
    let mut entries = vec![];
    match &css["entry"] {
        Value::Null => {}
        Value::String(s) => entries.push(("default".to_string(), base.join(s))),
        Value::Object(o) => for (k, v) in o { entries.push((k.clone(), base.join(v.as_str().ok_or(format!("[metadata.lazuli.css] entry.{k}: a path"))?))) },
        _ => return Err("[metadata.lazuli.css] entry: a path, or a table of them by platform".into()),
    }
    let mut plugins = vec![];
    match &css["plugins"] {
        Value::Null => {}
        Value::Object(o) => for (name, v) in o {
            let v = v.as_str().ok_or(format!("[metadata.lazuli.css] plugins.{name}: a version, like \"5.8.3\""))?;
            if plugin(name).is_none() { return Err(format!("[metadata.lazuli.css] plugins.{name}: lazuli fetches {} (another plugin: a file the CSS names, `@plugin \"./my-plugin.mjs\"`)", PLUGINS.iter().map(|p| p.name).collect::<Vec<_>>().join(", "))) }
            if v.is_empty() || !v.chars().all(|c| c.is_ascii_digit() || c == '.') { return Err(format!("[metadata.lazuli.css] plugins.{name} = \"{v}\": an exact version, like \"5.8.3\"")) }
            plugins.push((name.clone(), v.to_string()));
        },
        _ => return Err("[metadata.lazuli.css] plugins: a table, `plugins = { daisyui = \"5.8.3\" }`".into()),
    }
    for (k, e) in &entries { if !e.is_file() { return Err(format!("[metadata.lazuli.css] entry{}: no file {}", if k == "default" { String::new() } else { format!(".{k}") }, e.display())) } }

    // the workspace's crates (their `src`), and every crate that says where its classes are
    let pkgs = meta["packages"].as_array().cloned().unwrap_or_default();
    let members: Vec<&str> = meta["workspace_members"].as_array().map(|m| m.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    let used: Vec<&str> = meta["resolve"]["nodes"].as_array().map(|n| n.iter().filter_map(|n| n["id"].as_str()).collect()).unwrap_or_default();
    let mut sources = vec![];
    for p in &pkgs {
        let id = p["id"].as_str().unwrap_or_default();
        let Some(dir) = p["manifest_path"].as_str().and_then(|m| Path::new(m).parent()) else { continue };
        if members.contains(&id) { sources.push(dir.join("src")) }
        if !used.contains(&id) { continue }
        if let Some(list) = p["metadata"]["lazuli"]["css"]["sources"].as_array() {
            for s in list.iter().filter_map(Value::as_str) { sources.push(dir.join(s)) }
        }
    }
    sources.retain(|s| s.exists());
    sources.sort();
    sources.dedup();
    let own = pkg["metadata"]["lazuli"]["platforms"].as_object()
        .map(|o| o.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect()).unwrap_or_default();
    Ok(Some(Config { tailwind, entries, sources, plugins, own, lock: root.join("lazuli.lock") }))
}

/// The platform names a build for `platform` is (as lazuli's `platform="..."` reads them): the platform, its groups,
/// and the app's own names that hold for it (a `cfg(..)` in one counts as false here)
pub fn names(platform: &str, own: &[(String, String)]) -> Vec<String> {
    let mut n: Vec<String> = match platform {
        "web" => vec!["web"],
        "macos" | "windows" | "linux" => vec![platform, "desktop", "native"],
        "desktop" => vec!["desktop", "native"],
        "ios" | "android" => vec![platform, "mobile", "native"],
        p => vec![p],
    }.into_iter().map(String::from).collect();
    // (an own name may use another: until nothing changes)
    loop {
        let before = n.len();
        for (name, expr) in own {
            if !n.contains(name) && eval(expr, &n).unwrap_or(false) { n.push(name.clone()) }
        }
        if n.len() == before { break }
    }
    n
}

/// A platform expression (`ios | android`, `native & !desktop`, `cfg(..)`), given the names that hold
fn eval(src: &str, holds: &[String]) -> Option<bool> {
    let mut toks = vec![];
    let cs: Vec<char> = src.chars().collect();
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        if c.is_whitespace() { i += 1; continue }
        if "|&!()".contains(c) { toks.push(c.to_string()); i += 1; continue }
        let s = i;
        while i < cs.len() && (cs[i].is_alphanumeric() || cs[i] == '_' || cs[i] == '-') { i += 1 }
        if s == i { return None }
        let word: String = cs[s..i].iter().collect();
        if word == "cfg" && cs.get(i) == Some(&'(') {
            // (skipped to its closing parenthesis: not known here)
            let mut depth = 0;
            while i < cs.len() { if cs[i] == '(' { depth += 1 } if cs[i] == ')' { depth -= 1; if depth == 0 { i += 1; break } } i += 1 }
            toks.push("false".into());
        } else { toks.push(word) }
    }
    struct P<'a> { t: Vec<String>, i: usize, holds: &'a [String] }
    impl P<'_> {
        fn or(&mut self) -> Option<bool> { let mut v = self.and()?; while self.t.get(self.i).is_some_and(|t| t == "|") { self.i += 1; v |= self.and()? } Some(v) }
        fn and(&mut self) -> Option<bool> { let mut v = self.unary()?; while self.t.get(self.i).is_some_and(|t| t == "&") { self.i += 1; v &= self.unary()? } Some(v) }
        fn unary(&mut self) -> Option<bool> {
            let t = self.t.get(self.i)?.clone();
            self.i += 1;
            match t.as_str() {
                "!" => Some(!self.unary()?),
                "(" => { let v = self.or()?; (self.t.get(self.i)? == ")").then(|| { self.i += 1; v }) }
                "false" => Some(false),
                name => Some(self.holds.iter().any(|h| h == name)),
            }
        }
    }
    let mut p = P { t: toks, i: 0, holds };
    let v = p.or()?;
    (p.i == p.t.len()).then_some(v)
}

/// What Tailwind reads for a build for `platform`: the entry, the sources, the platform's variants
pub fn input(c: &Config, platform: &str) -> String {
    let names = names(platform, &c.own);
    let entry = c.entries.iter().find(|(k, _)| names.contains(k)).or_else(|| c.entries.iter().find(|(k, _)| k == "default"));
    let mut s = String::from("/* generated by lazuli (lazuli-cli, css.rs) for this build: do not edit */\n");
    match entry {
        Some((_, e)) => s += &format!("@import \"{}\";\n", css_str(e)),
        None => s += "@import \"tailwindcss\";\n",
    }
    for src in &c.sources { s += &format!("@source \"{}\";\n", css_str(src)) }
    // (a listed plugin is wanted: added when the app's CSS does not name it)
    for (name, _) in &c.plugins {
        if !entry.is_some_and(|(_, e)| names_plugin(e, name, &mut vec![])) { s += &format!("@plugin \"{name}\";\n") }
    }
    for n in &names { s += &format!("@custom-variant {n} {{ @slot; }}\n") }
    s
}

/// Whether `file`, or a file of the app's it imports, says `@plugin "<name>"` (`"daisyui"`, `"daisyui/theme"` does
/// not count: it is the themes, not the plugin)
fn names_plugin(file: &Path, name: &str, seen: &mut Vec<PathBuf>) -> bool {
    if seen.iter().any(|f| f == file) { return false }
    seen.push(file.to_path_buf());
    let Ok(text) = std::fs::read_to_string(file) else { return false };
    let quoted = |rest: &str| { let r = rest.trim_start(); let q = r.chars().next()?; ("\"'".contains(q)).then(|| r[1..].split(q).next().map(String::from))? };
    for part in text.split('@').skip(1) {
        if let Some(rest) = part.strip_prefix("plugin") { if quoted(rest).as_deref() == Some(name) { return true } }
        if let Some(rest) = part.strip_prefix("import") {
            if let Some(f) = quoted(rest).filter(|f| f.starts_with('.') || f.starts_with('/')) {
                let next = file.parent().unwrap_or(Path::new(".")).join(f);
                if names_plugin(&next, name, seen) { return true }
            }
        }
    }
    false
}

fn css_str(p: &Path) -> String { p.display().to_string().replace('\\', "/").replace('"', "\\\"") }

/// Builds the stylesheet for `platform` into `out` (minified for a release); `target` is cargo's target directory
pub fn build(c: &Config, platform: &str, target: &Path, out: &Path, release: bool) -> Result<(), String> {
    let exe = tailwind(c)?;
    let dir = target.join("lazuli/css").join(platform);
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let input_path = dir.join("input.css");
    std::fs::write(&input_path, input(c, platform)).map_err(|e| format!("cannot write {}: {e}", input_path.display()))?;
    if let Some(p) = out.parent() { std::fs::create_dir_all(p).map_err(|e| format!("cannot create {}: {e}", p.display()))? }
    let mut cmd = Command::new(&exe);
    cmd.arg("--input").arg(&input_path).arg("--output").arg(out).current_dir(&dir);
    // (the plugins, as packages Tailwind finds by name)
    let mut modules = vec![];
    for (name, v) in &c.plugins { modules.push(fetch_plugin(c, name, v)?) }
    if !modules.is_empty() { cmd.env("NODE_PATH", std::env::join_paths(&modules).map_err(|e| format!("NODE_PATH: {e}"))?); }
    if release { cmd.arg("--minify"); }
    let o = cmd.output().map_err(|e| format!("cannot run {}: {e}", exe.display()))?;
    if !o.status.success() {
        let err = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        let hint = PLUGINS.iter().find(|p| err.contains(&format!("Can't resolve '{}", p.name)) && !c.plugins.iter().any(|(n, _)| n == p.name))
            .map(|p| format!("\n  = help: lazuli fetches {}: list it, `plugins = {{ {} = \"<version>\" }}` in [metadata.lazuli.css]", p.name, p.name)).unwrap_or_default();
        return Err(format!("Tailwind CSS failed ({}):\n{err}{hint}", input_path.display()));
    }
    Ok(())
}

/// This machine's Tailwind release file
fn asset() -> Result<&'static str, String> {
    Ok(match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "tailwindcss-macos-arm64",
        ("macos", "x86_64") => "tailwindcss-macos-x64",
        ("linux", "aarch64") => "tailwindcss-linux-arm64",
        ("linux", "x86_64") => "tailwindcss-linux-x64",
        ("windows", "x86_64") => "tailwindcss-windows-x64.exe",
        (os, arch) => return Err(format!("Tailwind CSS has no standalone executable for {os} {arch}")),
    })
}

/// lazuli's cache: `LAZULI_CACHE`, else the platform's cache folder
fn cache() -> Result<PathBuf, String> {
    if let Some(d) = std::env::var_os("LAZULI_CACHE") { return Ok(PathBuf::from(d)) }
    let home = || std::env::var_os("HOME").map(PathBuf::from).ok_or("no HOME: set LAZULI_CACHE".to_string());
    Ok(if cfg!(target_os = "macos") { home()?.join("Library/Caches/lazuli") }
       else if cfg!(windows) { PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("no LOCALAPPDATA: set LAZULI_CACHE")?).join("lazuli") }
       else if let Some(x) = std::env::var_os("XDG_CACHE_HOME") { PathBuf::from(x).join("lazuli") }
       else { home()?.join(".cache/lazuli") })
}

/// The Tailwind executable of the configured version: from the cache (checked against the lock), else downloaded
fn tailwind(c: &Config) -> Result<PathBuf, String> {
    let asset = asset()?;
    let v = &c.tailwind;
    let path = cache()?.join("tailwindcss").join(v).join(asset);
    let locked = lock::get(&c.lock, "tailwindcss", v, asset)?;
    if path.is_file() {
        let sum = sha256(&path)?;
        return match locked {
            Some(l) if l != sum => Err(format!("{} does not match lazuli.lock (sha256 {sum}, the lock says {l}): delete it to download it again", path.display())),
            Some(_) => Ok(path),
            None => { lock::put(&c.lock, "tailwindcss", v, asset, &sum)?; Ok(path) }
        };
    }
    let base = format!("https://github.com/tailwindlabs/tailwindcss/releases/download/v{v}");
    eprintln!("lazuli: downloading Tailwind CSS v{v} ({asset}) from github.com/tailwindlabs/tailwindcss, into {}", path.display());
    let dir = path.parent().unwrap();
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let sums = String::from_utf8(fetch(&format!("{base}/sha256sums.txt"), &dir.join("sha256sums.txt.part"))?).map_err(|_| "sha256sums.txt: not text".to_string())?;
    let published = sums.lines().find_map(|l| { let (sum, name) = l.split_once(char::is_whitespace)?; (name.trim().trim_start_matches(['*', '.', '/']) == asset).then(|| sum.to_string()) })
        .ok_or(format!("Tailwind CSS v{v}'s sha256sums.txt lists no {asset}"))?;
    let part = dir.join(format!("{asset}.part"));
    fetch(&format!("{base}/{asset}"), &part)?;
    let sum = sha256(&part)?;
    let refuse = |why: String| { let _ = std::fs::remove_file(&part); Err(why) };
    if sum != published { return refuse(format!("the downloaded {asset} (sha256 {sum}) is not the one Tailwind CSS v{v} lists ({published}): not used")) }
    if let Some(l) = &locked { if *l != sum { return refuse(format!("the downloaded {asset} (sha256 {sum}) is not the one lazuli.lock records ({l}): not used")) } }
    #[cfg(unix)]
    { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o755)).map_err(|e| format!("cannot make {} executable: {e}", part.display()))?; }
    std::fs::rename(&part, &path).map_err(|e| format!("cannot move {} into place: {e}", part.display()))?;
    if locked.is_none() { lock::put(&c.lock, "tailwindcss", v, asset, &sum)?; }
    Ok(path)
}

/// A Tailwind plugin lazuli fetches: from a GitHub repository's releases, as an npm-style package
pub struct Plugin {
    pub name: &'static str,
    /// `owner/repo`; a release is tagged `v<version>`
    repo: &'static str,
    /// the release's files, and the package's exports (`.`, `./theme`) that name them
    files: &'static [(&'static str, &'static str)],
}
pub const PLUGINS: &[Plugin] = &[Plugin { name: "daisyui", repo: "saadeghi/daisyui", files: &[("daisyui.mjs", "."), ("daisyui-theme.mjs", "./theme")] }];
fn plugin(name: &str) -> Option<&'static Plugin> { PLUGINS.iter().find(|p| p.name == name) }

/// The plugin's files at `version`, in the cache as a package (`<cache>/<name>/<version>/node_modules/<name>/`): from
/// the cache when they match the lock, else downloaded and checked against the checksums GitHub lists for them.
/// Returns the `node_modules` folder (for NODE_PATH).
fn fetch_plugin(c: &Config, name: &str, version: &str) -> Result<PathBuf, String> {
    let p = plugin(name).ok_or(format!("no plugin {name}"))?;
    let modules = cache()?.join(name).join(version).join("node_modules");
    let pkg = modules.join(name);
    std::fs::create_dir_all(&pkg).map_err(|e| format!("cannot create {}: {e}", pkg.display()))?;
    let mut published: Option<Value> = None;
    for (file, _) in p.files {
        let path = pkg.join(file);
        let locked = lock::get(&c.lock, name, version, file)?;
        if path.is_file() {
            let sum = sha256(&path)?;
            match &locked {
                Some(l) if *l != sum => return Err(format!("{} does not match lazuli.lock (sha256 {sum}, the lock says {l}): delete it to download it again", path.display())),
                Some(_) => {}
                None => lock::put(&c.lock, name, version, file, &sum)?,
            }
            continue;
        }
        // what GitHub lists for the release's files (`digest`: sha256), once
        if published.is_none() {
            eprintln!("lazuli: downloading {name} v{version} from github.com/{}, into {}", p.repo, pkg.display());
            let api = pkg.join("release.json.part");
            let json = fetch(&format!("https://api.github.com/repos/{}/releases/tags/v{version}", p.repo), &api)?;
            let _ = std::fs::remove_file(&api);
            published = Some(serde_json::from_slice(&json).map_err(|e| format!("{name} v{version}: GitHub's answer: {e}"))?);
        }
        let assets = published.as_ref().and_then(|r| r["assets"].as_array()).ok_or(format!("{name} v{version}: GitHub lists no files for it (is it a release?)"))?;
        let asset = assets.iter().find(|a| a["name"] == *file).ok_or(format!("{name} v{version}'s release has no {file}"))?;
        let digest = asset["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).map(String::from);
        let part = pkg.join(format!("{file}.part"));
        fetch(asset["browser_download_url"].as_str().ok_or(format!("{name} v{version}: no URL for {file}"))?, &part)?;
        let sum = sha256(&part)?;
        let refuse = |why: String| { let _ = std::fs::remove_file(&part); Err(why) };
        match &digest {
            Some(d) if *d != sum => return refuse(format!("the downloaded {file} (sha256 {sum}) is not the one GitHub lists for {name} v{version} ({d}): not used")),
            Some(_) => {}
            None if locked.is_none() => eprintln!("lazuli: warning: GitHub lists no checksum for {name} v{version}'s {file}; lazuli.lock records the one downloaded"),
            None => {}
        }
        if let Some(l) = &locked { if *l != sum { return refuse(format!("the downloaded {file} (sha256 {sum}) is not the one lazuli.lock records ({l}): not used")) } }
        std::fs::rename(&part, &path).map_err(|e| format!("cannot move {} into place: {e}", part.display()))?;
        if locked.is_none() { lock::put(&c.lock, name, version, file, &sum)? }
    }
    // the package Tailwind resolves `@plugin "daisyui"` and `"daisyui/theme"` to
    let exports: serde_json::Map<String, Value> = p.files.iter().map(|(f, e)| (e.to_string(), Value::String(format!("./{f}")))).collect();
    let manifest = serde_json::json!({ "name": name, "version": version, "type": "module", "exports": exports });
    std::fs::write(pkg.join("package.json"), manifest.to_string()).map_err(|e| format!("cannot write {}: {e}", pkg.join("package.json").display()))?;
    Ok(modules)
}

/// `url`'s body (curl: on macOS, Linux and Windows), kept at `to`
fn fetch(url: &str, to: &Path) -> Result<Vec<u8>, String> {
    let st = Command::new("curl").args(["-fL", "--retry", "2", "--progress-bar", "-o"]).arg(to).arg(url).status().map_err(|e| format!("cannot run curl: {e}"))?;
    if !st.success() { let _ = std::fs::remove_file(to); return Err(format!("could not download {url}")) }
    let b = std::fs::read(to).map_err(|e| format!("cannot read {}: {e}", to.display()))?;
    if to.extension().is_some_and(|x| x == "part") && to.file_name().is_some_and(|n| n.to_string_lossy().starts_with("sha256sums")) { let _ = std::fs::remove_file(to); }
    Ok(b)
}

fn sha256(p: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let mut f = std::fs::File::open(p).map_err(|e| format!("cannot read {}: {e}", p.display()))?;
    let mut h = Sha256::new();
    std::io::copy(&mut f, &mut h).map_err(|e| format!("cannot read {}: {e}", p.display()))?;
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// `lazuli.lock`: what lazuli downloaded, by checksum
pub mod lock {
    use std::path::Path;
    const HEAD: &str = "# What lazuli downloaded, by checksum (lazuli-cli): commit it. A download that differs is refused.\n";

    fn entries(lock: &Path) -> Result<Vec<toml::Table>, String> {
        let Ok(text) = std::fs::read_to_string(lock) else { return Ok(vec![]) };
        let t: toml::Table = text.parse().map_err(|e| format!("{}: {e}", lock.display()))?;
        Ok(t.get("download").and_then(|d| d.as_array()).map(|a| a.iter().filter_map(|e| e.as_table().cloned()).collect()).unwrap_or_default())
    }
    fn s<'a>(e: &'a toml::Table, k: &str) -> &'a str { e.get(k).and_then(|v| v.as_str()).unwrap_or_default() }

    /// The checksum the lock records for `name` `version`'s `file`
    pub fn get(lock: &Path, name: &str, version: &str, file: &str) -> Result<Option<String>, String> {
        Ok(entries(lock)?.iter().find(|e| s(e, "name") == name && s(e, "version") == version && s(e, "file") == file).map(|e| s(e, "sha256").to_string()))
    }
    /// Records it (written sorted, so the file only changes when what it records does)
    pub fn put(lock: &Path, name: &str, version: &str, file: &str, sha256: &str) -> Result<(), String> {
        let mut all: Vec<[String; 4]> = entries(lock)?.iter().map(|e| [s(e, "name"), s(e, "version"), s(e, "file"), s(e, "sha256")].map(String::from)).collect();
        all.retain(|e| !(e[0] == name && e[1] == version && e[2] == file));
        all.push([name, version, file, sha256].map(String::from));
        all.sort();
        let mut out = String::from(HEAD);
        for [n, v, f, h] in all { out += &format!("\n[[download]]\nname = \"{n}\"\nversion = \"{v}\"\nfile = \"{f}\"\nsha256 = \"{h}\"\n") }
        std::fs::write(lock, out).map_err(|e| format!("cannot write {}: {e}", lock.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_names() {
        let own = vec![("tablet".to_string(), "ios | android".to_string()), ("big".to_string(), "desktop | tablet".to_string()), ("odd".to_string(), "cfg(unix) & web".to_string())];
        assert_eq!(names("macos", &own), ["macos", "desktop", "native", "big"]);
        assert_eq!(names("ios", &own), ["ios", "mobile", "native", "tablet", "big"]);
        assert_eq!(names("web", &own), ["web"]);
        assert_eq!(eval("!(web | ios) & native", &["android".into(), "native".into()]), Some(true));
        assert_eq!(eval("web |", &[]), None);
    }

    #[test]
    fn input_per_platform() {
        let c = Config { tailwind: "4.3.5".into(), entries: vec![("default".into(), "/a/app.css".into()), ("ios".into(), "/a/ios.css".into())], sources: vec!["/a/src".into()], plugins: vec![], own: vec![], lock: "/a/lazuli.lock".into() };
        let ios = input(&c, "ios");
        assert!(ios.contains("@import \"/a/ios.css\";") && ios.contains("@source \"/a/src\";") && ios.contains("@custom-variant mobile { @slot; }"));
        let web = input(&c, "web");
        assert!(web.contains("@import \"/a/app.css\";") && web.contains("@custom-variant web { @slot; }") && !web.contains("native"));
    }

    #[test]
    fn listed_plugins_are_added_unless_named() {
        let dir = std::env::temp_dir().join(format!("lazuli-plugin-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("ui")).unwrap();
        std::fs::write(dir.join("app.css"), "@import \"tailwindcss\";\n@import \"./ui/shared.css\";\n").unwrap();
        std::fs::write(dir.join("plain.css"), "@import \"tailwindcss\";\n@plugin \"daisyui/theme\" { name: \"x\"; }\n").unwrap();
        std::fs::write(dir.join("ui/shared.css"), "@plugin 'daisyui' {\n  themes: light --default;\n}\n").unwrap();
        let c = |entry: &str| Config { tailwind: "4.3.5".into(), entries: vec![("default".into(), dir.join(entry))], sources: vec![], plugins: vec![("daisyui".into(), "5.8.3".into())], own: vec![], lock: dir.join("lazuli.lock") };
        assert!(!input(&c("app.css"), "web").contains("@plugin \"daisyui\";"), "named in an import: not added");
        assert!(input(&c("plain.css"), "web").contains("@plugin \"daisyui\";"), "only the theme named: added");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn lock_round_trip() {
        let dir = std::env::temp_dir().join(format!("lazuli-lock-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let l = dir.join("lazuli.lock");
        lock::put(&l, "tailwindcss", "4.3.5", "tailwindcss-macos-arm64", "aa").unwrap();
        lock::put(&l, "tailwindcss", "4.3.5", "tailwindcss-linux-x64", "bb").unwrap();
        lock::put(&l, "tailwindcss", "4.3.5", "tailwindcss-macos-arm64", "cc").unwrap();
        assert_eq!(lock::get(&l, "tailwindcss", "4.3.5", "tailwindcss-macos-arm64").unwrap().as_deref(), Some("cc"));
        assert_eq!(lock::get(&l, "tailwindcss", "4.3.5", "tailwindcss-linux-x64").unwrap().as_deref(), Some("bb"));
        assert_eq!(lock::get(&l, "tailwindcss", "4.4.0", "tailwindcss-linux-x64").unwrap(), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
