//! Kobalte 2.0's exports (`@kobalte/core`'s modules) on lazuli-kobalte's port (ui/PORTING.md), for Kobalte's own tests
//! (harness/kobalte). Each is named `kobalte_<file>_<name>`, the file being Kobalte's (`separator/index.tsx`:
//! `kobalte_separator_index_Root`); the harness's config gives each ported file those names as its exports.
//! A component takes Solid's props object and returns what it renders (a node, or a function Solid's `insert`
//! reads), made by the facade's views over the DOM renderer.
use crate::web::{out, rethrow, val};
use lazuli::{Value, R};
use wasm_bindgen::prelude::*;

port::thread_local! { static INSTALLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
/// (once) the facade's views build with the DOM renderer: Solid's tests mount Kobalte's components, not `lazuli::mount`
fn install() {
    if INSTALLED.with(|i| i.replace(true)) { return }
    lazuli::view::set_renderer(&lazuli_web::renderer());
}
fn component(f: fn(Value) -> R<Value>, props: JsValue) -> Result<JsValue, JsValue> {
    install();
    rethrow(f(val(&props)).map(|v| out(&v)))
}

// polymorphic/polymorphic.tsx (and polymorphic/index.tsx, which re-exports it)
#[wasm_bindgen(js_name = kobalte_polymorphic_polymorphic_Polymorphic)]
pub fn polymorphic(props: JsValue) -> Result<JsValue, JsValue> { component(lazuli_kobalte::polymorphic::Polymorphic, props) }
#[wasm_bindgen(js_name = kobalte_polymorphic_index_Polymorphic)]
pub fn polymorphic_index(props: JsValue) -> Result<JsValue, JsValue> { component(lazuli_kobalte::polymorphic::Polymorphic, props) }

// separator/index.tsx
#[wasm_bindgen(js_name = kobalte_separator_index_Root)]
pub fn separator_root(props: JsValue) -> Result<JsValue, JsValue> { component(lazuli_kobalte::separator::Root, props) }
#[wasm_bindgen(js_name = kobalte_separator_index_Separator)]
pub fn separator(props: JsValue) -> Result<JsValue, JsValue> { component(lazuli_kobalte::separator::Separator, props) }

// button/index.tsx
#[wasm_bindgen(js_name = kobalte_button_index_Root)]
pub fn button_root(props: JsValue) -> Result<JsValue, JsValue> { component(lazuli_kobalte::button::Root, props) }
#[wasm_bindgen(js_name = kobalte_button_index_Button)]
pub fn button(props: JsValue) -> Result<JsValue, JsValue> { component(lazuli_kobalte::button::Button, props) }

// collapsible/index.tsx
#[wasm_bindgen(js_name = kobalte_collapsible_index_Root)]
pub fn collapsible_root(props: JsValue) -> Result<JsValue, JsValue> { component(lazuli_kobalte::collapsible::Root, props) }
#[wasm_bindgen(js_name = kobalte_collapsible_index_Trigger)]
pub fn collapsible_trigger(props: JsValue) -> Result<JsValue, JsValue> { component(lazuli_kobalte::collapsible::Trigger, props) }
#[wasm_bindgen(js_name = kobalte_collapsible_index_Content)]
pub fn collapsible_content(props: JsValue) -> Result<JsValue, JsValue> { component(lazuli_kobalte::collapsible::Content, props) }
