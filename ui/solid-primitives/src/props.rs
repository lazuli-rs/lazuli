//! `@solid-primitives/props` (`packages/props/src/combineProps.ts`): `combineStyle` and what it uses
use lazuli::Value;
use lazuli_signals::core::R;
use port::{Object, PropertyKey};

/// Converts an inline style string into an object (`"margin: 24px; border: 1px solid #121212"` is
/// `{ margin: "24px", border: "1px solid #121212" }`)
pub fn stringStyleToObject(style: &str) -> R<Object> {
    let object = Object::new();
    for declaration in style.split(';') {
        let mut from = 0;
        while let Some(at) = declaration[from..].find(':').map(|i| i + from) {
            if let Some(name) = readPropertyName(declaration, at) {
                object.set(&PropertyKey::str(&name), Value::with_eq(declaration[at + 1..].trim_start().to_string()))?;
                break;
            }
            from = at + 1;
        }
    }
    Ok(object)
}
fn isWordChar(c: u8) -> bool { c.is_ascii_alphanumeric() || c == b'_' }
/// Reads the property name that ends right before the `:` at `colon` (whitespace allowed in between): the trailing
/// run of word characters and hyphens. A single leading hyphen (vendor prefix) is not part of the name, custom
/// properties keep their `--`. Returns `None` (`""`) when there is no name.
fn readPropertyName(declaration: &str, colon: usize) -> Option<String> {
    let b = declaration.as_bytes();
    let mut end = colon;
    while end > 0 && (b[end - 1] as char).is_whitespace() { end -= 1 }
    let mut start = end;
    while start > 0 && (b[start - 1] == b'-' || isWordChar(b[start - 1])) { start -= 1 }
    let keepsPrefix = declaration[start..].starts_with("--") && b.get(start + 2).is_some_and(|c| isWordChar(*c));
    while !keepsPrefix && start < end && b[start] == b'-' { start += 1 }
    let name = &declaration[start..end];
    (!name.is_empty()).then(|| name.to_string())
}

/// Combines two style values (objects or strings): two strings joined, else one object, `b`'s keys winning
pub fn combineStyle(a: &Value, b: &Value) -> R<Value> {
    let (sa, sb) = (a.as_string(), b.as_string());
    if let (Some(x), Some(y)) = (&sa, &sb) { return Ok(Value::with_eq(format!("{x};{y}"))) }
    let a = match sa { Some(s) => stringStyleToObject(&s)?.to_value(), None => a.clone() };
    let b = match sb { Some(s) => stringStyleToObject(&s)?.to_value(), None => b.clone() };
    let out = Object::new();
    for src in [a, b] {
        if let Some(o) = Object::from_value(&src) { for k in o.keys()? { out.set(&k, o.get(&k)?)?; } }
    }
    Ok(out.to_value())
}
