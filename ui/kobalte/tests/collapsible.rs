//! (natively, in Blitz headlessly) Kobalte's `collapsible/collapsible.test.tsx`, case for case: the trigger opens and
//! closes the content; disabled, it doesn't; `onOpenChange` reports the change, uncontrolled and controlled.
#![cfg(not(limonite))]
use lazuli::blitz::{headless, Host};
use lazuli::port::{Func, Object, PropertyKey};
use lazuli::{props, Value, R};
use lazuli_kobalte::collapsible as Collapsible;
use std::cell::RefCell;
use std::rc::Rc;

thread_local! {
    static ROOT: RefCell<Option<fn() -> R<Value>>> = const { RefCell::new(None) };
    static CHANGES: RefCell<Vec<bool>> = const { RefCell::new(Vec::new()) };
}
fn text(s: &str) -> Value { Value::with_eq(s.to_string()) }
fn on_open_change() -> Value {
    Value::function(Func::from_rc(Rc::new(|_: &Value, a: &[Value]| { CHANGES.with(|c| c.borrow_mut().push(a[0].truthy())); Ok(Value::undefined()) })))
}
/// `<Example {...props}/>`: a Root with a Trigger and a Content
fn example(root: Value) -> R<Value> {
    let children = Value::new::<lazuli::signals::signals::Accessor>(Func::from_rc(Rc::new(|| {
        let t = Collapsible::Trigger(props! { "children": "Trigger" }?)?;
        let c = Collapsible::Content(props! { "children": "Content" }?)?;
        Ok(lazuli::flow::fragment(vec![t, c]))
    })));
    let o = Object::from_value(&root).unwrap();
    o.set(&PropertyKey::str("children"), children)?;
    Collapsible::Root(root)
}
fn app() -> R<Value> { example(ROOT.with(|r| r.borrow().unwrap())()?) }

struct Shown { host: Host }
impl Shown {
    fn of(root: fn() -> R<Value>) -> Shown {
        ROOT.with(|r| *r.borrow_mut() = Some(root));
        CHANGES.with(|c| c.borrow_mut().clear());
        let host = Host::new();
        std::mem::forget(lazuli::render_into(&host, app).expect("rendered"));
        headless::settle(&host);
        headless::layout(&host, 400, 300);
        Shown { host }
    }
    fn text(&self) -> String { let d = self.host.read(); d.get_node(self.host.root()).unwrap().text_content() }
    fn find(&self, want: &str) -> Option<blitz_dom::NodeId> {
        let d = self.host.read();
        let mut stack = vec![self.host.root()];
        while let Some(n) = stack.pop() {
            let node = d.get_node(n).unwrap();
            // (the innermost: an ancestor holding only it has the same text)
            if node.element_data().is_some() && node.text_content() == want && !node.children.iter().any(|c| d.get_node(*c).unwrap().element_data().is_some()) { return Some(n) }
            stack.extend(node.children.iter().copied());
        }
        None
    }
    fn click_trigger(&self) {
        let t = self.find("Trigger").expect("the trigger");
        headless::click(&self.host, t);
        headless::settle(&self.host);
        std::thread::sleep(std::time::Duration::from_millis(30));
        headless::settle(&self.host);
    }
}
fn changes() -> Vec<bool> { CHANGES.with(|c| c.borrow().clone()) }

#[test]
fn should_toggle_between_open_close_the_content_when_clicking_the_trigger() {
    let s = Shown::of(|| props! {});
    assert_eq!(s.text(), "Trigger");
    s.click_trigger();
    assert_eq!(s.text(), "TriggerContent");
    s.click_trigger();
    assert_eq!(s.text(), "Trigger", "closed again (presence: after its 0 ms exit)");
}
#[test]
fn should_not_open_the_content_when_clicking_the_trigger_if_disabled() {
    let s = Shown::of(|| props! { "disabled": true });
    s.click_trigger();
    assert_eq!(s.text(), "Trigger");
}
#[test]
fn should_close_content_when_clicking_the_trigger_and_collapsible_is_open_uncontrolled() {
    let s = Shown::of(|| props! { "defaultOpen": true, "onOpenChange": on_open_change() });
    assert_eq!(s.text(), "TriggerContent");
    s.click_trigger();
    assert_eq!(changes(), vec![false]);
    assert_eq!(s.text(), "Trigger");
}
#[test]
fn should_not_close_content_when_clicking_the_trigger_and_collapsible_is_open_controlled() {
    let s = Shown::of(|| props! { "open": true, "onOpenChange": on_open_change() });
    s.click_trigger();
    assert_eq!(changes(), vec![false]);
    assert_eq!(s.text(), "TriggerContent");
    let _ = text("");
}
