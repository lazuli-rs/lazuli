//! Platforms: which builds a piece of an app is in. An expression of platform names, `|` (or), `&` (and), `!` (not),
//! parentheses and `cfg(..)` (any cfg predicate), as a cfg predicate:
//!
//! * `web`: the browser's build, and its server's (a server renders what a browser shows);
//! * `desktop` (`macos`, `windows`, `linux`), `android`, `ios`: the native builds;
//! * `mobile` (`android | ios`), `native` (`desktop | mobile`);
//! * the app's own: `[package.metadata.lazuli.platforms]` in its Cargo.toml, `tablet = "ios | android"`.
//!
//! lazuli-cli says which platform a build is for (`--cfg lazuli_set --cfg lazuli_platform="web"`); without it, the
//! target does: limonite or the app's `server` feature is `web`, else the target's OS.
use proc_macro2::{Span, TokenStream as TS};
use std::collections::HashMap;

/// a built-in name's predicate (as text)
fn builtin(name: &str) -> Option<String> {
    let os = |p: &str, os: &str| format!("any(lazuli_platform = \"{p}\", all(not(lazuli_set), not(limonite), not(feature = \"server\"), {os}))");
    Some(match name {
        "web" => "any(lazuli_platform = \"web\", all(not(lazuli_set), any(limonite, feature = \"server\")))".into(),
        // (the CLI names the OS: `lazuli run --platform macos`; `desktop` names none, the target says which)
        "desktop" => format!("any(lazuli_platform = \"macos\", lazuli_platform = \"windows\", lazuli_platform = \"linux\", {})",
            os("desktop", "any(target_os = \"macos\", target_os = \"windows\", target_os = \"linux\")")),
        "android" => os("android", "target_os = \"android\""),
        "ios" => os("ios", "target_os = \"ios\""),
        "macos" | "windows" | "linux" => format!("all({}, target_os = \"{name}\")", builtin("desktop").unwrap()),
        "mobile" => format!("any({}, {})", builtin("android").unwrap(), builtin("ios").unwrap()),
        "native" => format!("any({}, {}, {})", builtin("desktop").unwrap(), builtin("android").unwrap(), builtin("ios").unwrap()),
        _ => return None,
    })
}

/// the app's own names (its Cargo.toml's `[package.metadata.lazuli.platforms]`)
fn own() -> HashMap<String, String> {
    let Ok(dir) = std::env::var("CARGO_MANIFEST_DIR") else { return HashMap::new() };
    let Ok(text) = std::fs::read_to_string(std::path::Path::new(&dir).join("Cargo.toml")) else { return HashMap::new() };
    let Ok(v) = text.parse::<toml::Table>() else { return HashMap::new() };
    v.get("package").and_then(|p| p.get("metadata")).and_then(|m| m.get("lazuli")).and_then(|l| l.get("platforms")).and_then(|p| p.as_table())
        .map(|t| t.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect()).unwrap_or_default()
}

/// `src` (an expression of platforms) as a cfg predicate
pub fn predicate(src: &str, span: Span) -> syn::Result<TS> {
    let own = own();
    let text = expr(src, &own, &mut vec![]).map_err(|e| syn::Error::new(span, format!("platform: {e}")))?;
    text.parse::<TS>().map_err(|e| syn::Error::new(span, format!("platform: {e}")))
}

fn expr(src: &str, own: &HashMap<String, String>, seen: &mut Vec<String>) -> Result<String, String> {
    let toks = lex(src)?;
    let mut p = P { t: toks, i: 0, own, seen };
    let e = p.or()?;
    if p.i != p.t.len() { return Err(format!("unexpected `{}` in `{src}`", p.t[p.i])) }
    Ok(e)
}

fn lex(s: &str) -> Result<Vec<String>, String> {
    let c: Vec<char> = s.chars().collect();
    let (mut out, mut i) = (vec![], 0);
    while i < c.len() {
        match c[i] {
            ' ' | '\t' | '\n' => i += 1,
            '|' | '&' | '!' | '(' | ')' => { out.push(c[i].to_string()); i += 1 }
            ch if ch.is_alphanumeric() || ch == '_' => {
                let st = i;
                while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_' || c[i] == '-') { i += 1 }
                let w: String = c[st..i].iter().collect();
                // `cfg(..)`: everything up to the matching parenthesis, as it is
                if w == "cfg" && c.get(i) == Some(&'(') {
                    let (mut depth, st) = (0, i);
                    while i < c.len() { if c[i] == '(' { depth += 1 } if c[i] == ')' { depth -= 1; if depth == 0 { break } } i += 1 }
                    if i >= c.len() { return Err("`cfg(` without its `)`".into()) }
                    out.push(format!("cfg{}", c[st..=i].iter().collect::<String>()));
                    i += 1;
                } else { out.push(w) }
            }
            ch => return Err(format!("`{ch}` is not part of a platform expression (names, |, &, !, parentheses, cfg(..))")),
        }
    }
    Ok(out)
}

struct P<'a> { t: Vec<String>, i: usize, own: &'a HashMap<String, String>, seen: &'a mut Vec<String> }
impl P<'_> {
    fn peek(&self) -> Option<&str> { self.t.get(self.i).map(|s| s.as_str()) }
    fn or(&mut self) -> Result<String, String> {
        let mut xs = vec![self.and()?];
        while self.peek() == Some("|") { self.i += 1; xs.push(self.and()?) }
        Ok(if xs.len() == 1 { xs.pop().unwrap() } else { format!("any({})", xs.join(", ")) })
    }
    fn and(&mut self) -> Result<String, String> {
        let mut xs = vec![self.unary()?];
        while self.peek() == Some("&") { self.i += 1; xs.push(self.unary()?) }
        Ok(if xs.len() == 1 { xs.pop().unwrap() } else { format!("all({})", xs.join(", ")) })
    }
    fn unary(&mut self) -> Result<String, String> {
        let Some(t) = self.peek().map(String::from) else { return Err("a platform expression ends too soon".into()) };
        self.i += 1;
        match t.as_str() {
            "!" => Ok(format!("not({})", self.unary()?)),
            "(" => { let e = self.or()?; if self.peek() != Some(")") { return Err("`(` without its `)`".into()) } self.i += 1; Ok(e) }
            t if t.starts_with("cfg(") => Ok(t[4..t.len() - 1].to_string()),
            name => {
                if let Some(src) = self.own.get(name) {
                    if self.seen.iter().any(|s| s == name) { return Err(format!("the platform `{name}` is defined by itself ({})", self.seen.join(" -> "))) }
                    self.seen.push(name.to_string());
                    let e = expr(src, self.own, self.seen).map_err(|e| format!("{e} (in `{name} = \"{src}\"`, Cargo.toml)"))?;
                    self.seen.pop();
                    return Ok(e);
                }
                builtin(name).ok_or_else(|| {
                    let mut names: Vec<&str> = vec!["web", "desktop", "macos", "windows", "linux", "android", "ios", "mobile", "native"];
                    names.extend(self.own.keys().map(|k| k.as_str()));
                    format!("no platform `{name}` (there are: {}; an app's own are in its Cargo.toml's [package.metadata.lazuli.platforms])", names.join(", "))
                })
            }
        }
    }
}
