//! (natively, in Blitz headlessly) typing into an `<input>`: Blitz's own text editing fires `input` events, and the
//! handler reads the field's text with the same `e.value()` the web uses.
#![cfg(not(limonite))]
use lazuli::blitz::{headless, Host};
use lazuli::{signal, view, Value, R};

fn app() -> R<Value> {
    let name = signal(String::new());
    view! {
        <div>
            <input on:input={move |e| name.set(e.value())}/>
            <p>"hello " {name}</p>
        </div>
    }
}

#[test]
fn typing_updates_a_signal() {
    let host = Host::new();
    let dispose = lazuli::render_into(&host, app).unwrap();
    headless::layout(&host, 320, 100);
    let (input, p) = { let d = host.read(); let div = d.get_node(d.get_node(host.root()).unwrap().children[0]).unwrap(); (div.children[0], div.children[1]) };
    let text = |h: &Host| h.read().get_node(p).unwrap().text_content();
    assert_eq!(text(&host), "hello ");
    headless::type_text(&host, input, "Ada");
    assert_eq!(text(&host), "hello Ada");
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/target/input-test");
    std::fs::create_dir_all(dir).unwrap();
    headless::render_png(&host, 320, 100, &format!("{dir}/typed.png"));
    dispose().unwrap();
}
