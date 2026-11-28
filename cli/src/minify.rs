//! (release builds) The client's script and the modules it imports from its own folder (rt.js, limonite-wasm.js), as one
//! module, minified with oxc. One module, not one per file, so the minifier sees which of rt.js's helpers the app
//! uses and leaves the rest out (as a bundler would): 37.3 KB brotli for the counter, against 45.5 KB minified file
//! by file.
//!
//! How the modules become one, each once and dependencies first:
//! * an `import { a, b } from "./x.js"` of a module in the folder is dropped (its names are then the module's own);
//! * `export` is dropped from every module but the app's;
//! * a top-level name two modules both declare is renamed in the one that is not the app, at its declaration and
//!   every reference (oxc's semantic analysis), and where other modules import it.
//!
//! What it does not take (aliased imports, `export { .. }` lists, `export default`, a namespace import) is an error:
//! it is not what limonite writes, and guessing would change the program.
//!
//! Chunks (`<app>.<function>.js`, code splitting: port::split!) stay files of their own, minified each. What they
//! imported from the modules now inside the app's (rt.js's helpers) they import from the app's module, which exports
//! it.
use oxc::allocator::Allocator;
use oxc::ast::ast::{ImportDeclarationSpecifier, ModuleExportName, Statement};
use oxc::codegen::{Codegen, CodegenOptions};
use oxc::minifier::{Minifier, MinifierOptions};
use oxc::parser::Parser;
use oxc::semantic::SemanticBuilder;
use oxc::span::{GetSpan, SourceType};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

/// A module of the folder, read: its text, what it imports from which module, and its own top-level names with
/// the spans that spell each (declaration and references)
struct Module { file: String, text: String, imports: Vec<(String, Vec<String>)>, cut: Vec<(u32, u32)>, own: BTreeMap<String, Vec<(u32, u32)>>, imported_refs: HashMap<String, Vec<(u32, u32)>> }

fn read(dir: &Path, file: &str, entry: bool) -> Result<Module, String> {
    let text = std::fs::read_to_string(dir.join(file)).map_err(|e| format!("{file}: {e}"))?;
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, &text, SourceType::mjs()).parse();
    if let Some(d) = ret.diagnostics.first() { return Err(format!("{file}: does not parse: {d}")) }
    let program = ret.program;
    let (mut imports, mut cut) = (vec![], vec![]);
    for s in &program.body {
        match s {
            Statement::ImportDeclaration(d) if d.source.value.starts_with("./") => {
                let from = d.source.value.trim_start_matches("./").to_string();
                let mut names = vec![];
                for sp in d.specifiers.iter().flatten() {
                    let ImportDeclarationSpecifier::ImportSpecifier(s) = sp else { return Err(format!("{file}: a default or namespace import from {from}")) };
                    let imported = match &s.imported { ModuleExportName::IdentifierName(i) => i.name.as_str(), ModuleExportName::IdentifierReference(i) => i.name.as_str(), ModuleExportName::StringLiteral(l) => l.value.as_str() };
                    if imported != s.local.name.as_str() { return Err(format!("{file}: an aliased import ({imported} as {})", s.local.name)) }
                    names.push(imported.to_string());
                }
                imports.push((from, names));
                cut.push((d.span.start, d.span.end));
            }
            Statement::ExportDeclaration(d) if !entry => cut.push((d.span.start, d.declaration.span().start)),
            Statement::ExportNamedDeclaration(_) | Statement::ExportFromDeclaration(_) if !entry => return Err(format!("{file}: an `export {{ .. }}` list")),
            Statement::ExportDefaultDeclaration(_) | Statement::ExportAllDeclaration(_) if !entry => return Err(format!("{file}: `export default` or `export *`")),
            _ => {}
        }
    }
    let sem = SemanticBuilder::new().with_build_nodes(true).build(&program).semantic;
    let sc = sem.scoping();
    let (mut own, mut imported_refs) = (BTreeMap::new(), HashMap::new());
    for (&name, &id) in sc.get_bindings(sc.root_scope_id()).iter() {
        let refs: Vec<(u32, u32)> = sc.get_resolved_reference_ids(id).iter().map(|&r| { let s = sem.nodes().get_node(sc.get_reference(r).node_id()).span(); (s.start, s.end) }).collect();
        if sc.symbol_flags(id).is_import() { imported_refs.insert(name.to_string(), refs); continue }
        let d = sc.symbol_span(id);
        let mut spans = vec![(d.start, d.end)];
        spans.extend(refs);
        own.insert(name.to_string(), spans);
    }
    Ok(Module { file: file.to_string(), text, imports, cut, own, imported_refs })
}

/// What a release build writes: the app's module, its chunks (each name and text), and the files now in the app's
#[derive(Debug)]
pub struct Bundle { pub main: String, pub chunks: Vec<(String, String)>, pub inlined: Vec<String> }

/// `entry` and what it imports from `dir`, as one minified module, and its chunks minified
pub fn bundle(dir: &Path, entry: &str) -> Result<Bundle, String> {
    // the modules, dependencies first
    let mut order: Vec<Module> = vec![];
    let mut seen = HashSet::new();
    fn visit(dir: &Path, file: &str, entry: bool, seen: &mut HashSet<String>, order: &mut Vec<Module>) -> Result<(), String> {
        if !seen.insert(file.to_string()) { return Ok(()) }
        let m = read(dir, file, entry)?;
        for (dep, _) in &m.imports { visit(dir, dep, false, seen, order)? }
        order.push(m);
        Ok(())
    }
    visit(dir, entry, true, &mut seen, &mut order)?;
    // the chunks: the entry's name, a function's, `.js`
    let stem = entry.trim_end_matches(".js");
    let mut chunk_files: Vec<String> = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?.flatten()
        .map(|e| e.file_name().to_string_lossy().to_string()).filter(|f| f.starts_with(&format!("{stem}.")) && f.ends_with(".js") && f != entry).collect();
    chunk_files.sort();
    let chunks: Vec<Module> = chunk_files.iter().map(|f| read(dir, f, true)).collect::<Result<_, _>>()?;
    let inlined_files: HashSet<String> = order.iter().filter(|m| m.file != entry).map(|m| m.file.clone()).collect();
    // names the app keeps; a dependency's name that clashes with one taken is renamed, there and where it is imported
    let mut taken: HashSet<String> = order.last().map(|m| m.own.keys().cloned().collect()).unwrap_or_default();
    let mut renamed: HashMap<(String, String), String> = HashMap::new();
    for m in order.iter().rev().skip(1) {
        for name in m.own.keys() {
            if taken.insert(name.clone()) { continue }
            let mut n = 1;
            let new = loop { let c = format!("{name}${}", m.file.trim_end_matches(".js").replace(|c: char| !c.is_ascii_alphanumeric(), "_")) + &if n > 1 { n.to_string() } else { String::new() }; if !taken.contains(&c) { break c } n += 1 };
            taken.insert(new.clone());
            renamed.insert((m.file.clone(), name.clone()), new);
        }
    }
    let mut out = String::new();
    // what the chunks import from a module that is now the entry's: the entry exports it (under its own name)
    let mut needed: Vec<(String, String)> = vec![];
    for c in &chunks { for (dep, names) in &c.imports { if inlined_files.contains(dep) { for n in names { let k = (dep.clone(), n.clone()); if !needed.contains(&k) { needed.push(k) } } } } }
    for m in &order {
        // the edits: cuts, and renamed names (a module's own, and what it imports from a renamed module)
        let mut edits: Vec<(u32, u32, String)> = m.cut.iter().map(|&(a, b)| (a, b, String::new())).collect();
        for (name, spans) in &m.own { if let Some(new) = renamed.get(&(m.file.clone(), name.clone())) { edits.extend(spans.iter().map(|&(a, b)| (a, b, new.clone()))) } }
        for (dep, names) in &m.imports {
            for n in names { if let Some(new) = renamed.get(&(dep.clone(), n.clone())) { edits.extend(m.imported_refs.get(n).into_iter().flatten().map(|&(a, b)| (a, b, new.clone()))) } }
        }
        edits.sort_by_key(|e| std::cmp::Reverse(e.0));
        let mut text = m.text.clone();
        let mut last = u32::MAX;
        for (a, b, r) in edits {
            if b > last { return Err(format!("{}: overlapping edits at {a}", m.file)) }
            text.replace_range(a as usize..b as usize, &r);
            last = a;
        }
        out.push_str(&text);
        out.push('\n');
    }
    if !needed.is_empty() {
        let main_own = order.last().map(|m| m.own.keys().cloned().collect::<HashSet<_>>()).unwrap_or_default();
        let mut list = vec![];
        for (dep, n) in &needed {
            if main_own.contains(n) { return Err(format!("a chunk imports {n} from {dep}, and {entry} has a {n} of its own")) }
            list.push(match renamed.get(&(dep.clone(), n.clone())) { Some(r) => format!("{r} as {n}"), None => n.clone() });
        }
        out += &format!("export {{ {} }};\n", list.join(", "));
    }
    let main = minify(&out).map_err(|e| format!("{entry} (with what it imports): {e}"))?;
    // each chunk: its imports of what is now the entry's, from the entry
    let mut done = vec![];
    for c in &chunks {
        let mut names: Vec<String> = vec![];
        let mut edits: Vec<(u32, u32)> = vec![];
        for ((dep, ns), span) in c.imports.iter().zip(&c.cut) { if inlined_files.contains(dep) { names.extend(ns.iter().cloned()); edits.push(*span) } }
        let mut text = c.text.clone();
        edits.sort_by_key(|e| std::cmp::Reverse(e.0));
        for (a, b) in edits { text.replace_range(a as usize..b as usize, "") }
        if !names.is_empty() { text = format!("import {{ {} }} from \"./{entry}\";\n{text}", names.join(", ")) }
        done.push((c.file.clone(), minify(&text).map_err(|e| format!("{}: {e}", c.file))?));
    }
    Ok(Bundle { main, chunks: done, inlined: order.iter().map(|m| m.file.clone()).collect() })
}

/// One module, minified (names mangled, top level too: nothing outside sees a module's own names)
pub fn minify(text: &str) -> Result<String, String> {
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, text, SourceType::mjs()).parse();
    if let Some(d) = ret.diagnostics.first() { return Err(format!("does not parse: {d}")) }
    let mut program = ret.program;
    // (a name declared twice: what joining the modules must not produce)
    let sem = SemanticBuilder::new().with_check_syntax_error(true).build(&program);
    if let Some(d) = sem.diagnostics.first() { return Err(format!("joined, it is not valid: {d}")) }
    let mut opts = MinifierOptions::default();
    if let Some(m) = opts.mangle.as_mut() { m.top_level = Some(true) }
    let m = Minifier::new(opts).minify(&alloc, &mut program);
    Ok(Codegen::new().with_options(CodegenOptions::minify()).with_scoping(m.scoping).build(&program).code)
}

#[cfg(test)]
mod tests {
    use super::bundle;
    use std::path::PathBuf;

    fn folder(files: &[(&str, &str)]) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lazuli-minify-{}-{}", std::process::id(), files.len() * 31 + files[0].1.len()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for (n, t) in files { std::fs::write(d.join(n), t).unwrap() }
        d
    }
    fn run(code: &str) -> String {
        let out = std::process::Command::new("node").args(["--input-type=module", "-e", code]).output().expect("node");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    #[test]
    fn modules_become_one_and_clashing_names_stay_apart() {
        // rt.js: a helper of its own named as one of the app's (`flush`), and an export (`tag`) the app also declares
        // for itself; mid.js imports `tag` from rt.js and the app imports from mid.js
        let d = folder(&[
            ("rt.js", "function flush() { return 'rt flush'; }\nexport function helper() { return flush(); }\nexport function tag() { return 'rt tag'; }\nexport function unused() { return 'never'; }\n"),
            ("mid.js", "import { tag } from \"./rt.js\";\nexport function midTag() { return tag(); }\n"),
            ("app.js", "import { helper } from \"./rt.js\";\nimport { midTag } from \"./mid.js\";\nfunction flush() { return 'app flush'; }\nfunction tag() { return 'app tag'; }\nconsole.log([flush(), helper(), tag(), midTag()].join(','));\n"),
        ]);
        let b = bundle(&d, "app.js").unwrap();
        let (code, files) = (b.main, b.inlined);
        assert_eq!(files, ["rt.js", "mid.js", "app.js"], "dependencies first, each once");
        assert_eq!(run(&code), "app flush,rt flush,app tag,rt tag");
        assert!(!code.contains("never"), "what nothing uses is left out: {code}");
        assert!(!code.contains("import"), "{code}");
    }

    #[test]
    fn chunks_import_the_runtime_from_the_app() {
        // app.js loads a chunk; the chunk uses a runtime helper whose name clashes with one of the app's (renamed in the
        // joined module, exported under its own name) and something of the app's own
        let d = folder(&[
            ("rt.js", "function flush() { return 'rt'; }\nexport function helper() { return flush(); }\n"),
            ("app.js", "import { helper } from \"./rt.js\";\nfunction flush() { return 'app'; }\nfunction own() { return 'own'; }\nexport { own };\nimport(\"./app.page.js\").then((m) => console.log([flush(), helper(), m.page()].join(',')));\n"),
            ("app.page.js", "import { own } from \"./app.js\";\nimport { helper } from \"./rt.js\";\nfunction page() { return own() + '+' + helper(); }\nexport { page };\n"),
        ]);
        let b = bundle(&d, "app.js").unwrap();
        assert_eq!(b.chunks.len(), 1);
        let out = d.join("out");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("app.js"), &b.main).unwrap();
        for (f, t) in &b.chunks { assert!(!t.contains("rt.js"), "{t}"); std::fs::write(out.join(f), t).unwrap() }
        let r = std::process::Command::new("node").arg(out.join("app.js")).output().unwrap();
        assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
        assert_eq!(String::from_utf8_lossy(&r.stdout).trim(), "app,rt,own+rt");
    }

    #[test]
    fn what_limonite_does_not_write_is_refused() {
        let d = folder(&[("rt.js", "export function a() {}\n"), ("app.js", "import { a as b } from \"./rt.js\";\nb();\n")]);
        assert!(bundle(&d, "app.js").unwrap_err().contains("aliased import"));
        let d = folder(&[("rt.js", "function a() {}\nexport { a };\n"), ("app.js", "import { a } from \"./rt.js\";\na();\n")]);
        assert!(bundle(&d, "app.js").unwrap_err().contains("export { .. }"));
    }
}
