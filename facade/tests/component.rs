//! (natively, in Blitz headlessly) `#[component]`: props declared as parameters. Required, optional (`Option` and
//! `Default`), `default = expr`, string literals and closures converted to the prop's type, generic components (`T`
//! inferred from the values), and children (required, optional, a render function).
#![cfg(not(limonite))]
use lazuli::blitz::{headless, Host};
use lazuli::view::ToText;
use lazuli::{component, signal, view, Children, Value, R};
use std::rc::Rc;

/// required `label`; optional `note` (`None` when absent); optional `count` (its `Default`, 0); `sep` with a default;
/// optional children
#[component]
fn Tag(label: String, #[prop(optional)] note: Option<String>, #[prop(optional)] count: u32, #[prop(default = ": ".to_string())] sep: String, children: Option<Children>) -> R<Value> {
    let note = note.map(|n| format!(" ({n})")).unwrap_or_default();
    view! { <b>{label} {sep} {count} {note} "|" {children}</b> }
}

/// required children; a callback prop (a closure becomes the `Rc<dyn Fn(u32)>`); `mut` parameters
#[component]
fn Panel(mut title: String, on_pick: Rc<dyn Fn(u32)>, children: Children) -> R<Value> {
    title.push('!');
    on_pick(7);
    view! { <section><h2>{title}</h2>{children}</section> }
}

/// generic: `T` from the values given (`a={1u32}`), or from a closure's result
#[component]
fn Pair<T: ToText + 'static>(a: T, b: T, #[prop(default = "+".to_string())] sep: String) -> R<Value> {
    view! { <i>{a.to_text()} {sep} {b.to_text()}</i> }
}
#[component]
fn Lazy<T: ToText + 'static>(get: Rc<dyn Fn() -> T>) -> R<Value> {
    view! { <u>{move || get().to_text()}</u> }
}

/// a render function as children (as `<For>` takes its rows)
#[component]
fn Repeat(times: u32, children: Rc<dyn Fn(u32) -> R<Value>>) -> R<Value> {
    let mut parts = vec![];
    for i in 0..times { parts.push(children(i)?) }
    Ok(lazuli::flow::fragment(parts))
}

port::thread_local! { static PICKED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) }; }

fn app() -> R<Value> {
    let n = signal(1u32);
    view! {
        <div>
            <Tag label="a"/>
            <Tag label={String::from("b")} note="n" count={3u32} sep="="/>
            <Tag label="c">"kid"</Tag>
            <Panel title="P" on_pick={|v: u32| PICKED.with(|p| p.set(v))}>"body" <em>"!"</em></Panel>
            <Pair a={1u32} b={2u32}/>
            <Pair a={'x'} b={'y'} sep="&"/>
            <Lazy get={move || n.get() * 10}/>
            <Repeat times={3u32}>{|i: u32| view! { <s>{i}</s> }}</Repeat>
            <button on:click={move |_| n.update(|v| *v += 1)}>"+"</button>
        </div>
    }
}

#[test]
fn component_props() {
    let host = Host::new();
    let dispose = lazuli::render_into(&host, app).unwrap();
    headless::layout(&host, 400, 200);
    let text = |h: &Host| { let d = h.read(); d.get_node(d.get_node(h.root()).unwrap().children[0]).unwrap().text_content() };
    let want = |lazy: &str| format!("a: 0|b=3 (n)|c: 0|kidP!body!1+2x&y{lazy}012+");
    assert_eq!(text(&host), want("10"));
    assert_eq!(PICKED.with(|p| p.get()), 7, "the closure given as `on_pick` was called");
    let button = { let d = host.read(); let div = d.get_node(d.get_node(host.root()).unwrap().children[0]).unwrap(); *div.children.last().unwrap() };
    headless::click(&host, button);
    headless::settle(&host);
    assert_eq!(text(&host), want("20"), "a generic component's closure prop stays reactive");
    dispose().unwrap();
    headless::settle(&host);
    assert!(host.read().get_node(host.root()).unwrap().children.is_empty());
}
