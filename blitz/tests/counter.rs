//! The Lazuli counter natively: a component on lazuli-signals, rendered by the universal renderer into Blitz's
//! document, clicked with synthetic pointer events, the frame's step running the reactive update. Written against the
//! renderer directly (the `view!` macro will generate this). PNGs in `target/counter-test/`.
#![allow(non_snake_case)]
use lazuli_blitz::render::{node_value, renderer};
use lazuli_blitz::{headless, Host};
use lazuli_signals::core::types::WriteArg;
use lazuli_signals::signals::{createSignal, Accessor};
use port::{Func, Value};
use std::rc::Rc;

fn num(n: f64) -> Value { Value::with_eq(n) }
fn thunk(f: impl Fn() -> lazuli_signals::core::R<Value> + 'static) -> Value { Value::new::<Accessor>(Func::from_rc(Rc::new(f))) }

#[test]
fn counter_renders_clicks_and_updates() {
    let host = Host::new();
    let r = renderer(&host);
    let (count, setCount) = createSignal(num(0.0), None);

    // <div><span>"count: " {count}</span><button onClick={() => setCount(c => c + 1)}>"+1"</button></div>
    let r2 = r.clone();
    let App = move || -> lazuli_signals::core::R<Value> {
        let div = r2.createElement("div", None)?;
        let span = r2.createElement("span", None)?;
        r2.insertNode(&span, &r2.createTextNode("count: ")?, &Value::undefined())?;
        let c = count.clone();
        r2.insert(&span, thunk(move || c.get()), Value::null(), Value::undefined(), None)?;
        let button = r2.createElement("button", None)?;
        let set = setCount.clone();
        let onClick = Value::function(Func::from_rc(Rc::new(move |_this: &Value, _args: &[Value]| {
            set(WriteArg::Update(Func::from_rc(Rc::new(|c: Value| Ok(num(c.to_number() + 1.0))))))?;
            Ok(Value::undefined())
        })));
        r2.setProp(&button, "onClick", onClick, &Value::undefined())?;
        r2.insertNode(&button, &r2.createTextNode("+1")?, &Value::undefined())?;
        r2.insertNode(&div, &span, &Value::undefined())?;
        r2.insertNode(&div, &button, &Value::undefined())?;
        Ok(div)
    };
    let root = node_value(&host, host.root());
    let dispose = r.render(&Func::from_rc(Rc::new(App)), &root).unwrap();

    let text = |h: &Host| { let d = h.read(); let root = d.get_node(h.root()).unwrap(); d.get_node(root.children[0]).unwrap().text_content() };
    let button = { let d = host.read(); let div = d.get_node(d.get_node(host.root()).unwrap().children[0]).unwrap(); div.children[1] };
    assert_eq!(text(&host), "count: 0+1");

    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/target/counter-test");
    std::fs::create_dir_all(dir).unwrap();
    headless::render_png(&host, 320, 100, &format!("{dir}/0.png"));
    for i in 1..=3 {
        headless::click(&host, button);
        headless::settle(&host);
        assert_eq!(text(&host), format!("count: {i}+1"));
    }
    headless::render_png(&host, 320, 100, &format!("{dir}/3.png"));

    // disposed: the mount is removed; the detached nodes are dropped with their listeners once no handle names them
    dispose().unwrap();
    headless::settle(&host);
    assert!(host.read().get_node(host.root()).unwrap().children.is_empty());
}
