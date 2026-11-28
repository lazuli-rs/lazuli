//! (natively, in Blitz headlessly) `view!` and `Signal` beyond the counter: two updates in one handler, a reactive
//! attribute, a closure child, a nested `view!`, and the signals freed with the root.
#![cfg(not(limonite))]
use lazuli::blitz::{headless, Host};
use lazuli::{signal, view, Value, R};

fn app() -> R<Value> {
    let n = signal(1);
    view! {
        <section>
            <p class={move || if n.get() % 2 == 0 { "even" } else { "odd" }}>"n=" {n} " doubled=" {move || n.get() * 2}</p>
            {view! { <i>"nested"</i> }}
            <button on:click={move |_| { n.update(|v| *v += 1); n.update(|v| *v += 1) }}>"+2"</button>
        </section>
    }
}

#[test]
fn reactive_attributes_children_and_updates() {
    let host = Host::new();
    let dispose = lazuli::render_into(&host, app).unwrap();
    headless::layout(&host, 320, 120);
    let (text, p_class, button) = {
        let d = host.read();
        let section = d.get_node(d.get_node(host.root()).unwrap().children[0]).unwrap();
        let p = section.children[0];
        // (by tag: a part followed by siblings has a marker node before them)
        let button = *section.children.iter().find(|c| d.get_node(**c).unwrap().data.is_element_with_tag_name(&blitz_dom::local_name!("button"))).unwrap();
        (move |h: &Host| h.read().get_node(h.read().get_node(h.root()).unwrap().children[0]).unwrap().text_content(), move |h: &Host| h.read().get_node(p).unwrap().attr(blitz_dom::local_name!("class")).map(|s| s.to_string()), button)
    };
    assert_eq!(text(&host), "n=1 doubled=2nested+2");
    assert_eq!(p_class(&host).as_deref(), Some("odd"));
    headless::click(&host, button);
    headless::settle(&host);
    assert_eq!(text(&host), "n=3 doubled=6nested+2", "both updates in one handler count");
    assert_eq!(p_class(&host).as_deref(), Some("odd"));
    headless::click(&host, button);
    headless::settle(&host);
    assert_eq!(text(&host), "n=5 doubled=10nested+2");

    // disposing frees the signal table's slot; what's left is collectable
    dispose().unwrap();
    headless::settle(&host);
    assert!(host.read().get_node(host.root()).unwrap().children.is_empty());
}
