//! The site's data, as Rust: data/ecosystem.toml (the Ecosystem page's entries) and data/survey.toml (crates whose
//! own tests were run under Limonite) become OUT_DIR/data.rs. Read here, so the browser's code carries no TOML parser;
//! an entry with a missing or unknown field stops the build, saying which.
use std::fmt::Write;

fn main() {
    println!("cargo:rerun-if-changed=data");
    let mut out = String::new();
    let ecosystem = table("data/ecosystem.toml");
    out += "pub const ENTRIES: &[Entry] = &[\n";
    for (i, e) in array(&ecosystem, "entry").iter().enumerate() {
        let at = format!("data/ecosystem.toml, entry {}", i + 1);
        let project = one_of(e, "project", &["limonite", "lazuli"], &at);
        let kind = one_of(e, "kind", &["drop-in", "port", "library"], &at);
        let replaces = e.get("replaces").and_then(|v| v.as_str()).map(|s| format!("Some({s:?})")).unwrap_or("None".into());
        writeln!(out, "    Entry {{ project: {project:?}, kind: {kind:?}, name: {:?}, replaces: {replaces}, what: {:?}, link: {:?}, by: {:?} }},",
            text(e, "name", &at), text(e, "what", &at), text(e, "link", &at), text(e, "by", &at)).unwrap();
    }
    out += "];\n";
    let survey = table("data/survey.toml");
    writeln!(out, "pub const SURVEY_DATE: &str = {:?};", text(&survey, "date", "data/survey.toml")).unwrap();
    out += "pub const SURVEY: &[(&str, &str, u32, u32)] = &[\n";
    for (i, c) in array(&survey, "crate").iter().enumerate() {
        let at = format!("data/survey.toml, crate {}", i + 1);
        let n = |k: &str| c.get(k).and_then(|v| v.as_integer()).unwrap_or_else(|| panic!("{at}: `{k}` (a number) is missing"));
        writeln!(out, "    ({:?}, {:?}, {}, {}),", text(c, "name", &at), text(c, "version", &at), n("same"), n("total")).unwrap();
    }
    out += "];\n";
    std::fs::write(std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("data.rs"), out).unwrap();
}

fn table(path: &str) -> toml::Table {
    let s = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    s.parse().unwrap_or_else(|e| panic!("{path}: {e}"))
}
fn array<'a>(t: &'a toml::Table, key: &str) -> Vec<&'a toml::Table> {
    t.get(key).and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|v| v.as_table()).collect()).unwrap_or_default()
}
fn text<'a>(t: &'a toml::Table, key: &str, at: &str) -> &'a str {
    t.get(key).and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()).unwrap_or_else(|| panic!("{at}: `{key}` (text) is missing"))
}
fn one_of<'a>(t: &'a toml::Table, key: &str, allowed: &[&str], at: &str) -> &'a str {
    let v = text(t, key, at);
    if !allowed.contains(&v) { panic!("{at}: `{key}` is {v:?}; it is one of {allowed:?}") }
    v
}
