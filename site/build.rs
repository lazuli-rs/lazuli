//! The site's data, as Rust: data/ecosystem.toml (Lazuli's crates), and from the limonite checkout beside this
//! repository its ecosystem.toml (drop-ins and libraries) and its crate survey (survey/results, survey/expected.toml),
//! become OUT_DIR/data.rs. Read here, so the browser's code carries no TOML parser;
//! an entry with a missing or unknown field stops the build, saying which.
use std::fmt::Write;

fn main() {
    println!("cargo:rerun-if-changed=data");
    let mut out = String::new();
    // the limonite checkout beside this repository (LIMONITE_DIR overrides where it is)
    let limonite = std::env::var("LIMONITE_DIR").unwrap_or_else(|_| "../../limonite".into());
    println!("cargo:rerun-if-env-changed=LIMONITE_DIR");
    // the ecosystem: Lazuli's crates (data/ecosystem.toml) and Limonite's drop-ins and libraries (its ecosystem.toml)
    let limonite_eco = format!("{limonite}/ecosystem.toml");
    println!("cargo:rerun-if-changed={limonite_eco}");
    out += "pub const ENTRIES: &[Entry] = &[\n";
    for (project, path, kinds) in [("lazuli", "data/ecosystem.toml".to_string(), &["port", "library"][..]), ("limonite", limonite_eco, &["drop-in", "library"][..])] {
        let t = table(&path);
        for (i, e) in array(&t, "entry").iter().enumerate() {
            let at = format!("{path}, entry {}", i + 1);
            let kind = one_of(e, "kind", kinds, &at);
            let replaces = e.get("replaces").and_then(|v| v.as_str()).map(|s| format!("Some({s:?})")).unwrap_or("None".into());
            let on_port = e.get("on_port").map(|v| v.as_bool().unwrap_or_else(|| panic!("{at}: `on_port` is true or false"))).unwrap_or(false);
            writeln!(out, "    Entry {{ project: {project:?}, kind: {kind:?}, name: {:?}, replaces: {replaces}, what: {:?}, link: {:?}, by: {:?}, on_port: {on_port} }},",
                text(e, "name", &at), text(e, "what", &at), text(e, "link", &at), text(e, "by", &at)).unwrap();
        }
    }
    out += "];\n";
    // the crate survey: Limonite's survey/results and survey/expected.toml, from the limonite checkout beside this
    // repository (LIMONITE overrides where it is)
    let survey = std::path::Path::new(&limonite).join("survey");
    println!("cargo:rerun-if-changed={}", survey.join("results").display());
    println!("cargo:rerun-if-changed={}", survey.join("expected.toml").display());
    let expected = std::fs::read_to_string(survey.join("expected.toml")).unwrap_or_else(|e| panic!("{}: {e} (the limonite checkout beside this repository, or LIMONITE_DIR)", survey.join("expected.toml").display()));
    let expected: toml::Table = expected.parse().unwrap_or_else(|e| panic!("limonite's survey/expected.toml: {e}"));
    let entries = array(&expected, "difference");
    let mut files: Vec<_> = std::fs::read_dir(survey.join("results")).expect("limonite's survey/results").flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
    files.sort();
    let mut date = String::new();
    out += "pub const SURVEY: &[SurveyCrate] = &[\n";
    for f in files {
        let r: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&f).unwrap()).unwrap_or_else(|e| panic!("{}: {e}", f.display()));
        let crate_name = r["crate"].as_str().unwrap();
        if r["date"].as_str().unwrap_or("") > date.as_str() { date = r["date"].as_str().unwrap().to_string() }
        // each difference's group: the expected.toml entry that names it, else unexplained
        let mut groups: Vec<(String, String, Vec<String>)> = vec![];
        for d in r["differences"].as_array().unwrap() {
            let test = d["test"].as_str().unwrap();
            let name = test.rsplit_once('#').filter(|(_, n)| n.chars().all(|c| c.is_ascii_digit())).map(|(b, _)| b).unwrap_or(test);
            let hit = entries.iter().find(|e| text(e, "crate", "expected.toml") == crate_name
                && e.get("tests").and_then(|t| t.as_array()).is_some_and(|ts| ts.iter().filter_map(|t| t.as_str()).any(|p| glob(p, name))));
            let (category, reason) = match hit { Some(e) => (text(e, "category", "expected.toml").to_string(), text(e, "reason", "expected.toml").to_string()), None => ("unexplained".to_string(), d["why"].as_str().unwrap_or("").to_string()) };
            match groups.iter_mut().find(|g| g.0 == category && g.1 == reason) { Some(g) => g.2.push(test.to_string()), None => groups.push((category, reason, vec![test.to_string()])) }
        }
        let problem = r["problem"].as_str().map(|p| format!("Some({p:?})")).unwrap_or("None".into());
        write!(out, "    SurveyCrate {{ name: {crate_name:?}, version: {:?}, native: {}, same: {}, problem: {problem}, groups: &[", r["version"].as_str().unwrap(), r["native"], r["same"]).unwrap();
        for (c, reason, tests) in &groups { write!(out, "({c:?}, {reason:?}, &{tests:?}), ").unwrap(); }
        out += "] },\n";
    }
    out += "];\n";
    let date = chrono_like(&date);
    writeln!(out, "pub const SURVEY_DATE: &str = {date:?};").unwrap();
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

/// `*` stands for any text
fn glob(pattern: &str, name: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 { return pattern == name }
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if !name.starts_with(first) || !name[first.len()..].ends_with(last) || name.len() < first.len() + last.len() { return false }
    let mut rest = &name[first.len()..name.len() - last.len()];
    for p in &parts[1..parts.len() - 1] { match rest.find(p) { Some(i) => rest = &rest[i + p.len()..], None => return false } }
    true
}

/// 2026-11-28 -> November 28, 2026
fn chrono_like(iso: &str) -> String {
    let months = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let mut it = iso.split('-');
    match (it.next(), it.next().and_then(|m| m.parse::<usize>().ok()), it.next().and_then(|d| d.parse::<u32>().ok())) {
        (Some(y), Some(m), Some(d)) if (1..=12).contains(&m) => format!("{} {d}, {y}", months[m - 1]),
        _ => iso.to_string(),
    }
}
