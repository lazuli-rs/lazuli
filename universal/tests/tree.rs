//! The renderer over a tiny in-memory tree (a `RendererOptions` over a Rust node type): a component rendered, updated
//! through a signal, a list reordered (reconciled: the same nodes moved), the tree checked after each step, then
//! disposed. Runs natively and compiled to JS.
#![allow(non_snake_case)]
mod host;
use host::*;
use lazuli_signals::signals::createSignal;
use lazuli_universal::{createComponent, createRenderer};
use port::{Func, Object, PropertyKey, Value};
use std::rc::Rc;

#[test]
fn renders_updates_and_reconciles() {
    let r = createRenderer(tree_options());
    let lis: Vec<Value> = (1..=4).map(|i| {
        let li = r.createElement("li", None).unwrap();
        r.insertNode(&li, &r.createTextNode(&i.to_string()).unwrap(), &Value::undefined()).unwrap();
        li
    }).collect();
    let (count, setCount) = createSignal(Value::with_eq(0.0), None);
    let (list, setList) = createSignal(items(&lis), None);
    let App = app(&r, count.to_fn(), list.to_fn());
    let props = Object::new();
    props.set(&PropertyKey::str("class"), Value::with_eq(String::from("app"))).unwrap();

    let root = make("root", "");
    let props_v = props.to_value();
    let dispose = r.render(&Func::from_rc(Rc::new(move || createComponent(&App, props_v.clone()))), &root).unwrap();
    assert_eq!(html(&root), "<div class=\"app\"><span>0</span><p>n=0</p><ul><li>1</li><li>2</li><li>3</li><li>4</li></ul></div>");

    // a signal write updates the text in place
    let text = node(&root).unwrap().children.get(0).unwrap().children.get(0).unwrap().children.get(0).unwrap();
    write(&setCount, Value::with_eq(1.5));
    assert_eq!(html(&root), "<div class=\"app\"><span>1.5</span><p>n=1.5</p><ul><li>1</li><li>2</li><li>3</li><li>4</li></ul></div>");
    write(&setCount, Value::with_eq(42.0));
    let span = node(&root).unwrap().children.get(0).unwrap().children.get(0).unwrap();
    assert!(span.children.get(0).unwrap().same(&text), "the text node is kept and its text replaced");

    // reorders move the same nodes: reverse (end swaps), rotate (prefix/suffix, map), remove head and tail, insert
    let ul = || node(&root).unwrap().children.get(0).unwrap().children.get(2).unwrap();
    let li = |i: usize| lis[i].get::<Node>();
    write(&setList, items(&[lis[3].clone(), lis[2].clone(), lis[1].clone(), lis[0].clone()]));
    assert_eq!(html(&root), "<div class=\"app\"><span>42</span><p>n=42</p><ul><li>4</li><li>3</li><li>2</li><li>1</li></ul></div>");
    assert!(ul().children.get(0).unwrap().same(&li(3)) && ul().children.get(3).unwrap().same(&li(0)));
    write(&setList, items(&[lis[2].clone(), lis[1].clone(), lis[0].clone(), lis[3].clone()]));
    assert_eq!(html(&root), "<div class=\"app\"><span>42</span><p>n=42</p><ul><li>3</li><li>2</li><li>1</li><li>4</li></ul></div>");
    write(&setList, items(&[lis[1].clone(), lis[0].clone()]));
    assert_eq!(html(&root), "<div class=\"app\"><span>42</span><p>n=42</p><ul><li>2</li><li>1</li></ul></div>");
    assert!(li(2).parent.get().is_none() && li(3).parent.get().is_none(), "removed nodes are detached");
    write(&setList, items(&[lis[1].clone(), lis[3].clone(), lis[0].clone(), lis[2].clone()]));
    assert_eq!(html(&root), "<div class=\"app\"><span>42</span><p>n=42</p><ul><li>2</li><li>4</li><li>1</li><li>3</li></ul></div>");
    assert!((0..4).all(|i| ul().children.get([2, 0, 3, 1][i]).unwrap().same(&li(i))), "the same nodes, moved");

    // disposed: the mount is removed, and writes no longer reach the tree
    dispose().unwrap();
    assert_eq!(html(&root), "");
    write(&setCount, Value::with_eq(7.0));
    assert_eq!(span.children.get(0).unwrap().text.get(), "42");
    dispose().unwrap();
}

#[test]
fn numbers_print_as_js_does() {
    use lazuli_universal::universal::numberToString as s;
    for (x, js) in [(0.0, "0"), (-0.0, "0"), (7.0, "7"), (-12.0, "-12"), (1.5, "1.5"), (0.1, "0.1"), (1e21, "1e+21"), (1.5e21, "1.5e+21"),
        (123456789012345680000.0, "123456789012345680000"), (1e-6, "0.000001"), (1e-7, "1e-7"), (1.25e-7, "1.25e-7"), (f64::NAN, "NaN"),
        (f64::INFINITY, "Infinity"), (f64::NEG_INFINITY, "-Infinity"), (0.30000000000000004, "0.30000000000000004")] {
        assert_eq!(s(x), js, "{x}");
    }
}
