//! The app's stylesheet, for native builds: `LAZULI_CSS` names it (lazuli-cli builds it with Tailwind and sets it), and
//! it is compiled in (`OUT_DIR/lazuli.css`; `mount` gives it to the webview or Blitz). Without it, none. The browser's
//! build links the stylesheet from its page instead.
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=LAZULI_CSS");
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("lazuli.css");
    let css = match std::env::var("LAZULI_CSS") {
        Ok(path) if !path.is_empty() => {
            println!("cargo:rerun-if-changed={path}");
            std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("LAZULI_CSS: cannot read {path}: {e}"))
        }
        _ => String::new(),
    };
    std::fs::write(&out, css).expect("lazuli: cannot write the stylesheet");
}
