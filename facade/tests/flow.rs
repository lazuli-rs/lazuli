//! (natively, in Blitz headlessly) components and control flow: `<Show>` with a fallback, `<For>` over a list that
//! reorders and grows, a user component with hand-written props (`#[derive(Props)]`) and children.
#![cfg(not(limonite))]
#![allow(non_snake_case)]
use lazuli::blitz::{headless, Host};
use lazuli::{signal, view, Children, For, Item, Props, Show, Value, R};

// the hand-written style: a props struct and a function of it (`#[component]` writes both from parameters)
#[derive(Props)]
struct BadgeProps { label: String, children: Option<Children> }
fn Badge(p: BadgeProps) -> R<Value> {
    let BadgeProps { label, children } = p;
    view! { <b>{label} ":" {children}</b> }
}

fn app() -> R<Value> {
    let n = signal(0);
    let items = signal(vec![1u32, 2, 3]);
    view! {
        <div>
            <button on:click={move |_| n.update(|v| *v += 1)}>"+"</button>
            <button on:click={move |_| items.update(|v| { v.reverse(); v.push(4) })}>"r"</button>
            <Show when={move || n.get() >= 2} fallback={|| view! { <i>"low"</i> }}>
                <em>"high"</em>
            </Show>
            <ul><For each={move || items.get()}>{|x: Item<u32>| view! { <li>{x}</li> }}</For></ul>
            <Badge label="tag">"child"</Badge>
        </div>
    }
}

#[test]
fn show_for_and_components() {
    let host = Host::new();
    let dispose = lazuli::render_into(&host, app).unwrap();
    headless::layout(&host, 320, 160);
    let text = |h: &Host| { let d = h.read(); d.get_node(d.get_node(h.root()).unwrap().children[0]).unwrap().text_content() };
    let (inc, rev) = { let d = host.read(); let div = d.get_node(d.get_node(host.root()).unwrap().children[0]).unwrap(); (div.children[0], div.children[1]) };
    assert_eq!(text(&host), "+rlow123tag:child");
    headless::click(&host, inc);
    headless::settle(&host);
    assert_eq!(text(&host), "+rlow123tag:child", "1 < 2: still the fallback");
    headless::click(&host, inc);
    headless::settle(&host);
    assert_eq!(text(&host), "+rhigh123tag:child", "the children once the condition flips");
    headless::click(&host, rev);
    headless::settle(&host);
    assert_eq!(text(&host), "+rhigh3214tag:child", "rows reordered and one added");
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/target/flow-test");
    std::fs::create_dir_all(dir).unwrap();
    headless::render_png(&host, 320, 160, &format!("{dir}/after.png"));
    dispose().unwrap();
    headless::settle(&host);
    assert!(host.read().get_node(host.root()).unwrap().children.is_empty());
}
