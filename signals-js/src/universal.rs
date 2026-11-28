//! `createRenderer` (`@solidjs/universal`, lazuli-universal) for JS callers: Solid's JS options object in (the host's
//! node operations as JS functions), a JS object of functions with Solid's member names out. It lives in this module
//! because an app has one copy of the reactive core: the renderer's effects are this module's.
//!
//! The edge, as the rest of the module's: a host node is the JS object itself (`JsAny`); a children tree from JS
//! (what an accessor returns, a static value, `render`'s tree, a props object's `children`) becomes the tree the
//! renderer reads (`host_child`: arrays as `Array`s, zero-argument functions as thunks, strings and numbers as Rust
//! ones, `null` as `undefined`); what goes back to JS is the JS value it is (`out`).
#![allow(improper_ctypes, clashing_extern_declarations)]
use crate::web::*;
use lazuli_signals::signals::Accessor;
use lazuli_universal::{createRenderer_edge, Component, Renderer, RendererEffectOptions, RendererOptions};
use port::web::JsAny;
use port::{Array, Func, Object, Value};
use std::rc::Rc;
use wasm_bindgen::prelude::*;

unsafe extern "C" {
    #[link_name = "js:= ({})"]
    fn object() -> JsValue;
    #[link_name = "js:= String($0)"]
    fn js_string(v: &JsValue) -> String;
}

fn undef() -> JsValue { JsValue::undefined() }
/// `f()` with `this` undefined
fn call_0(f: &JsValue) -> R<JsValue> { call_js(f, &undef(), &[]) }
/// the `i`th of a JS function's arguments (`args` is the array `js_fn_args` hands over)
fn arg(args: &JsValue, i: usize) -> JsValue { unsafe { at(args, i as f64) } }

/// a children tree from JS, as the renderer reads it (see the module)
fn host_child(j: &JsValue) -> Value {
    if unsafe { is_fn(j) } && unsafe { length(j) } == 0.0 {
        let f = j.clone();
        let v = Value::new::<Accessor>(Func::from_rc(Rc::new(move || Ok(host_child(&call_0(&f)?))) as Rc<dyn Fn() -> R<Value>>));
        remember(&v, j);
        return v;
    }
    if unsafe { is_array(j) } {
        let a = Array::new();
        for i in 0..unsafe { length(j) } as usize { a.push(host_child(&unsafe { at(j, i as f64) })) }
        return Value::new(a);
    }
    if let Some(s) = j.as_string() { return Value::with_eq(s) }
    if let Some(n) = j.as_f64() { return Value::with_eq(n) }
    if let Some(b) = j.as_bool() { return Value::with_eq(b) }
    if j.is_null() { return Value::undefined() }
    val(j)
}
/// a value the renderer read from a props object, as a children tree (`createRenderer_edge`'s `childIn`)
fn child_value(v: Value) -> R<Value> { Ok(if v.is::<JsAny>() { host_child(&out(&v)) } else { v }) }
/// `insert`'s `accessor`: any function is called (`typeof accessor === "function"`), its result read as a tree
fn accessor_in(j: &JsValue) -> Value {
    if !unsafe { is_fn(j) } { return host_child(j) }
    let f = j.clone();
    let v = Value::new::<Accessor>(Func::from_rc(Rc::new(move || Ok(host_child(&call_0(&f)?))) as Rc<dyn Fn() -> R<Value>>));
    remember(&v, j);
    v
}
/// `() => T` from JS, its result as it is
fn plain_accessor(j: &JsValue) -> Accessor { let f = j.clone(); Func::from_rc(Rc::new(move || Ok(val(&call_0(&f)?))) as Rc<dyn Fn() -> R<Value>>) }
/// `spread`'s `props`: an array of sources, a function source, or one source (a function as a thunk: `resolveSource`
/// calls it; an object as itself)
fn props_in(j: &JsValue) -> Value {
    let one = |j: &JsValue| if unsafe { is_fn(j) } { Value::new(plain_accessor(j)) } else { val(j) };
    if unsafe { is_array(j) } {
        let a = Array::new();
        for i in 0..unsafe { length(j) } as usize { a.push(one(&unsafe { at(j, i as f64) })) }
        return Value::new(a);
    }
    one(j)
}
/// `RendererEffectOptions` (and the keys the renderer passes on with it): `None` for a non-object
fn effect_options_in(o: &JsValue) -> Option<RendererEffectOptions> {
    if !unsafe { is_object(o) } { return None }
    let on = prop(o, "onUpdate");
    Some(RendererEffectOptions {
        name: opt_str(o, "name"),
        loc: opt_str(o, "loc"),
        defer: opt_bool(o, "defer"),
        schedule: opt_bool(o, "schedule"),
        sync: if unsafe { has(o, "sync") } { Some(opt_bool(o, "sync")) } else { None },
        scope: opt_bool(o, "scope"),
        onUpdate: if unsafe { is_fn(&on) } { Some(Func::from_rc(Rc::new(move |v: &Value| call_js(&on, &undef(), &[&out(v)]).map(|_| ())))) } else { None },
    })
}

/// Solid's options object as `RendererOptions`: each member a JS function called with `this` undefined (as Solid's
/// destructured ones are); `createSentinel` absent (`undefined`) and `cleanupNodes` falsy are `None`
fn renderer_options(o: &JsValue) -> RendererOptions {
    let f = |k: &str| prop(o, k);
    let (createElement, createTextNode, replaceText, isTextNode, setProperty) = (f("createElement"), f("createTextNode"), f("replaceText"), f("isTextNode"), f("setProperty"));
    let (insertNode, removeNode, getParentNode, getFirstChild, getNextSibling) = (f("insertNode"), f("removeNode"), f("getParentNode"), f("getFirstChild"), f("getNextSibling"));
    let (createSentinel, cleanupNodes) = (f("createSentinel"), f("cleanupNodes"));
    let node_fn = |g: JsValue| Func::from_rc(Rc::new(move |n: &Value| Ok(val(&call_js(&g, &undef(), &[&out(n)])?))) as Rc<dyn Fn(&Value) -> R<Value>>);
    RendererOptions {
        createElement: Func::from_rc(Rc::new(move |tag: &str, staticProps: Option<&Object>| {
            let sp = staticProps.map(|p| out(&p.to_value())).unwrap_or_else(undef);
            Ok(val(&call_js(&createElement, &undef(), &[&JsValue::from_str(tag), &sp])?))
        })),
        createTextNode: Func::from_rc(Rc::new(move |value: &str| Ok(val(&call_js(&createTextNode, &undef(), &[&JsValue::from_str(value)])?)))),
        createSentinel: if createSentinel.is_undefined() { None } else {
            Some(Func::from_rc(Rc::new(move || Ok(val(&call_0(&createSentinel)?)))))
        },
        replaceText: Func::from_rc(Rc::new(move |n: &Value, value: &str| call_js(&replaceText, &undef(), &[&out(n), &JsValue::from_str(value)]).map(|_| ()))),
        isTextNode: Func::from_rc(Rc::new(move |n: &Value| Ok(unsafe { truthy(&call_js(&isTextNode, &undef(), &[&out(n)])?) }))),
        setProperty: Func::from_rc(Rc::new(move |n: &Value, name: &str, value: &Value, prev: &Value| {
            call_js(&setProperty, &undef(), &[&out(n), &JsValue::from_str(name), &out(value), &out(prev)]).map(|_| ())
        })),
        insertNode: Func::from_rc(Rc::new(move |p: &Value, n: &Value, anchor: &Value| call_js(&insertNode, &undef(), &[&out(p), &out(n), &out(anchor)]).map(|_| ()))),
        removeNode: Func::from_rc(Rc::new(move |p: &Value, n: &Value| call_js(&removeNode, &undef(), &[&out(p), &out(n)]).map(|_| ()))),
        cleanupNodes: if !unsafe { truthy(&cleanupNodes) } { None } else {
            Some(Func::from_rc(Rc::new(move |p: &Value, nodes: &Array<Value>| call_js(&cleanupNodes, &undef(), &[&out(p), &out(&Value::new(nodes.clone()))]).map(|_| ()))))
        },
        getParentNode: node_fn(getParentNode),
        getFirstChild: node_fn(getFirstChild),
        getNextSibling: node_fn(getNextSibling),
    }
}

/// `o[name] = (...args) => f(args)`
fn member(o: &JsValue, name: &str, f: impl Fn(JsValue) -> R<JsValue> + 'static) { unsafe { set_prop(o, &JsValue::from_str(name), &js_fn_args(f)) } }

/// `createRenderer(options)`: `{ render, effect, memo, createComponent, createElement, createTextNode, insertNode,
/// insert, spread, setProp, mergeProps, applyRef, ref }`
#[wasm_bindgen(js_name = createRenderer)]
pub fn create_renderer(options: JsValue) -> JsValue {
    install_errors();
    let r: Renderer = createRenderer_edge(renderer_options(&options), Some(Func::from_rc(Rc::new(child_value) as Rc<dyn Fn(Value) -> R<Value>>)));
    let o = unsafe { object() };
    let r_ = r.clone();
    member(&o, "render", move |a| {
        let code = arg(&a, 0);
        let code: Accessor = Func::from_rc(Rc::new(move || Ok(host_child(&call_0(&code)?))) as Rc<dyn Fn() -> R<Value>>);
        let dispose = r_.render(&code, &val(&arg(&a, 1)))?;
        Ok(js_fn0(move || dispose().map(|_| undef())))
    });
    let r_ = r.clone();
    member(&o, "insert", move |a| {
        let initial = arg(&a, 3);
        let initial = if initial.is_undefined() { Value::undefined() } else { host_child(&initial) };
        r_.insert(&val(&arg(&a, 0)), accessor_in(&arg(&a, 1)), val(&arg(&a, 2)), initial, effect_options_in(&arg(&a, 4)).as_ref())?;
        Ok(undef())
    });
    let r_ = r.clone();
    member(&o, "spread", move |a| {
        let prev = r_.spread(&val(&arg(&a, 0)), props_in(&arg(&a, 1)), unsafe { truthy(&arg(&a, 2)) }, effect_options_in(&arg(&a, 3)).as_ref())?;
        Ok(out(&prev.to_value()))
    });
    let r_ = r.clone();
    member(&o, "createElement", move |a| {
        let sp = Object::from_value(&val(&arg(&a, 1)));
        Ok(out(&r_.createElement(&unsafe { js_string(&arg(&a, 0)) }, sp.as_ref())?))
    });
    let r_ = r.clone();
    member(&o, "createTextNode", move |a| Ok(out(&r_.createTextNode(&unsafe { js_string(&arg(&a, 0)) })?)));
    let r_ = r.clone();
    member(&o, "insertNode", move |a| { r_.insertNode(&val(&arg(&a, 0)), &val(&arg(&a, 1)), &val(&arg(&a, 2)))?; Ok(undef()) });
    let r_ = r.clone();
    member(&o, "setProp", move |a| Ok(out(&r_.setProp(&val(&arg(&a, 0)), &unsafe { js_string(&arg(&a, 1)) }, val(&arg(&a, 2)), &val(&arg(&a, 3)))?)));
    // `mergeProps` is solid-js's `merge`
    unsafe { set_prop(&o, &JsValue::from_str("mergeProps"), &crate::exports::merge_export()) }
    let r_ = r.clone();
    member(&o, "effect", move |a| {
        let options = arg(&a, 2);
        r_.effect(compute_fn(&arg(&a, 0)), effect_fn(&arg(&a, 1), &opt_str(&options, "name").filter(|n| !n.is_empty()).unwrap_or_else(|| "effect".into())), effect_options_in(&options).as_ref())?;
        Ok(undef())
    });
    let r_ = r.clone();
    member(&o, "memo", move |a| {
        let f = arg(&a, 0);
        let m = r_.memo(&plain_accessor(&f), unsafe { truthy(&arg(&a, 1)) })?;
        // no owner: `fn` itself
        Ok(if m.is::<Accessor>() { f } else { out(&m) })
    });
    let r_ = r.clone();
    member(&o, "createComponent", move |a| {
        let comp = arg(&a, 0);
        let c: Component = Func::from_rc(Rc::new(move |props: Value| Ok(val(&call_js(&comp, &undef(), &[&out(&props)])?))));
        Ok(out(&r_.createComponent(&c, val(&arg(&a, 1)))?))
    });
    let r_ = r.clone();
    member(&o, "applyRef", move |a| { r_.applyRef(&val(&arg(&a, 0)), &val(&arg(&a, 1)))?; Ok(undef()) });
    let r_ = r.clone();
    member(&o, "ref", move |a| { r_.r#ref(&plain_accessor(&arg(&a, 0)), &val(&arg(&a, 1)))?; Ok(undef()) });
    o
}
