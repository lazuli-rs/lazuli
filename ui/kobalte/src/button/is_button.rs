//! `button/is-button.ts`
//! Portions of this file are based on code from ariakit (MIT Licensed, Copyright (c) Diego Haz).

const BUTTON_INPUT_TYPES: [&str; 6] = ["button", "color", "file", "image", "reset", "submit"];

/// Checks whether an element (its tag name and `type`) is a native HTML button element.
pub fn isButton(tagName: &str, r#type: Option<&str>) -> bool {
    let tagName = tagName.to_ascii_lowercase();
    if tagName == "button" { return true }
    if tagName == "input" { if let Some(t) = r#type.filter(|t| !t.is_empty()) { return BUTTON_INPUT_TYPES.contains(&t) } }
    false
}
