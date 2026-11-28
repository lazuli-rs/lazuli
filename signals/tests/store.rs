//! Plain stores through store.rs, against Solid 2.0.4 itself: the scenario of `tests/ref/store.mjs`, whose output
//! Solid printed into `tests/ref/store.out`. Runs natively and compiled to JS.
use lazuli_signals::core::core::computed;
use lazuli_signals::core::effect::{effect, EffectOptions};
use lazuli_signals::core::owner::createRoot;
use lazuli_signals::core::scheduler::flush;
use lazuli_signals::core::core::read;
use lazuli_signals::store::store::{createStore, deep, snapshot};
use lazuli_signals::store::types::DraftFn;
use port::{Func, Object, PropertyKey, Thrown, Value};
use std::cell::RefCell;
use std::rc::Rc;

type Log = Rc<RefCell<Vec<String>>>;
fn k(s: &str) -> PropertyKey { PropertyKey::str(s) }
fn num(n: f64) -> Value { Value::with_eq(n) }
fn obj(v: &Value) -> Object { Object::from_value(v).expect("an object") }
fn draft(f: impl Fn(Object) -> Result<Value, Thrown> + 'static) -> DraftFn { Func::from_rc(Rc::new(f)) }
fn json(v: &Value) -> String { port::json::stringify(v).unwrap().unwrap_or_default() }
/// `"" + v` for the numbers and booleans this scenario logs
fn show(v: &Value) -> String {
    if v.is::<bool>() { return v.get::<bool>().to_string() }
    if v.is::<String>() { return v.get::<String>() }
    format!("{}", v.to_number())
}
/// `createEffect(compute, v => log.push(label + v))`
fn watch(log: &Log, label: &'static str, compute: impl Fn() -> Result<Value, Thrown> + 'static) -> Result<(), Thrown> {
    let l = log.clone();
    effect(
        Func::from_rc(Rc::new(move |_| compute())),
        Func::from_rc(Rc::new(move |v: Value, _prev: Value| { l.borrow_mut().push(format!("{label}{}", show(&v))); Ok(None) })),
        None,
        Some(EffectOptions { user: true, ..Default::default() }),
    )
}

#[test]
fn plain_store_matches_solid() {
    let log: Log = Rc::default();
    let say = |s: String| log.borrow_mut().push(s);

    // const [s, set] = createStore({ a: 1, list: [1, 2], nested: { x: 1 } })
    let init = Object::new();
    init.set(&k("a"), num(1.0)).unwrap();
    let list = Object::new_array();
    list.set(&PropertyKey::index(0), num(1.0)).unwrap();
    list.set(&PropertyKey::index(1), num(2.0)).unwrap();
    init.set(&k("list"), list.to_value()).unwrap();
    let nested = Object::new();
    nested.set(&k("x"), num(1.0)).unwrap();
    init.set(&k("nested"), nested.to_value()).unwrap();
    let (s, set) = createStore(&init, None).unwrap();
    say(format!("a {}", show(&s.get(&k("a")).unwrap())));

    let l = log.clone();
    let s1 = s.clone();
    createRoot(move |_| {
        let s = s1.clone();
        watch(&l, "effect a ", move || s.get(&k("a")))?;
        let s = s1.clone();
        watch(&l, "effect len ", move || obj(&s.get(&k("list"))?).get(&k("length")))?;
        let s = s1.clone();
        watch(&l, "effect x ", move || obj(&s.get(&k("nested"))?).get(&k("x")))?;
        let s = s1.clone();
        watch(&l, "effect has b ", move || Ok(Value::with_eq(s.has(&k("b"))?)))?;
        let s = s1.clone();
        watch(&l, "effect keys ", move || {
            let keys: Vec<String> = s.keys()?.iter().map(|k| k.as_str().unwrap()).collect();
            Ok(Value::with_eq(keys.join(",")))
        })?;
        Ok(())
    }, None, false).unwrap();
    flush().unwrap();

    set(draft(|d| { d.set(&k("a"), num(2.0))?; Ok(Value::undefined()) })).unwrap();
    say(format!("after set, before flush {}", show(&s.get(&k("a")).unwrap())));
    flush().unwrap();
    say(format!("after flush {}", show(&s.get(&k("a")).unwrap())));

    // d.list.push(3)
    set(draft(|d| {
        let l = obj(&d.get(&k("list"))?);
        let n = l.get(&k("length"))?.to_number() as u32;
        l.set(&PropertyKey::index(n), num(3.0))?;
        Ok(Value::undefined())
    })).unwrap();
    flush().unwrap();
    say(format!("list {}", json(&snapshot(s.get(&k("list")).unwrap()).unwrap())));

    set(draft(|d| { obj(&d.get(&k("nested"))?).set(&k("x"), num(5.0))?; Ok(Value::undefined()) })).unwrap();
    flush().unwrap();
    set(draft(|d| { d.set(&k("b"), num(1.0))?; Ok(Value::undefined()) })).unwrap();
    flush().unwrap();
    set(draft(|d| { d.delete(&k("b"))?; Ok(Value::undefined()) })).unwrap();
    flush().unwrap();
    set(draft(|d| { d.set(&k("a"), num(2.0))?; Ok(Value::undefined()) })).unwrap();
    flush().unwrap();
    say("-- same value written".into());

    // set(() => ({ a: 10, list: [9], nested: { x: 7 } }))
    set(draft(|_| {
        let o = Object::new();
        o.set(&k("a"), num(10.0))?;
        let l = Object::new_array();
        l.set(&PropertyKey::index(0), num(9.0))?;
        o.set(&k("list"), l.to_value())?;
        let n = Object::new();
        n.set(&k("x"), num(7.0))?;
        o.set(&k("nested"), n.to_value())?;
        Ok(o.to_value())
    })).unwrap();
    flush().unwrap();
    say(format!("snapshot {}", json(&snapshot(s.to_value()).unwrap())));

    // const m = createMemo(() => JSON.stringify(deep(s)))
    let sm = s.clone();
    let m = computed(Func::from_rc(Rc::new(move |_| Ok(Value::with_eq(json(&deep(sm.to_value())?))))), None).unwrap();
    say(format!("deep {}", show(&read(&m).unwrap())));
    set(draft(|d| { obj(&d.get(&k("nested"))?).set(&k("x"), num(8.0))?; Ok(Value::undefined()) })).unwrap();
    flush().unwrap();
    say(format!("deep after {}", show(&read(&m).unwrap())));
    let (n1, n2) = (obj(&s.get(&k("nested")).unwrap()), obj(&s.get(&k("nested")).unwrap()));
    say(format!("proxy stable {}", n1.same(&n2)));

    let want = include_str!("ref/store.out").trim_end().lines().collect::<Vec<_>>().join("\n");
    assert_eq!(log.borrow().join("\n"), want);
}

fn len(o: &Object) -> Result<u32, Thrown> { Ok(o.get(&k("length"))?.to_number() as u32) }
fn row(id: f64, v: &str) -> Value {
    let r = Object::new();
    r.set(&k("id"), num(id)).unwrap();
    r.set(&k("v"), Value::with_eq(v.to_string())).unwrap();
    r.to_value()
}
/// `a.push(x)` as JS's does it: Get length, Set index, Set length
fn push(a: &Object, x: Value) -> Result<(), Thrown> {
    let n = len(a)?;
    a.set(&PropertyKey::index(n), x)?;
    a.set(&k("length"), num(n as f64 + 1.0))?;
    Ok(())
}
/// `a.splice(0, 0, x)` as JS's does it: shift each element up (HasProperty, Get, Set), Set 0, Set length
fn unshift_by_splice(a: &Object, x: Value) -> Result<(), Thrown> {
    let n = len(a)?;
    let mut i = n;
    while i > 0 {
        let from = PropertyKey::index(i - 1);
        if a.has(&from)? { let v = a.get(&from)?; a.set(&PropertyKey::index(i), v)?; } else { a.delete(&PropertyKey::index(i))?; }
        i -= 1;
    }
    a.set(&PropertyKey::index(0), x)?;
    a.set(&k("length"), num(n as f64 + 1.0))?;
    Ok(())
}
/// `JSON.stringify(v)` of a string value read from a store (`"" + v`)
fn text(v: &Value) -> String { port::json::stringify(v).unwrap().unwrap_or_default().trim_matches('"').to_string() }

#[test]
fn arrays_and_wide_records_match_solid() {
    let log: Log = Rc::default();
    let say = |s: String| log.borrow_mut().push(s);

    let wide = Object::new();
    for i in 0..40 { wide.set(&k(&format!("k{i}")), num(i as f64)).unwrap(); }
    let rows = Object::new_array();
    rows.set(&PropertyKey::index(0), row(1.0, "a")).unwrap();
    rows.set(&PropertyKey::index(1), row(2.0, "b")).unwrap();
    let init = Object::new();
    init.set(&k("rows"), rows.to_value()).unwrap();
    init.set(&k("wide"), wide.to_value()).unwrap();
    let (t, set) = createStore(&init, None).unwrap();

    let l = log.clone();
    let t1 = t.clone();
    createRoot(move |_| {
        let t = t1.clone();
        // t.rows.map(r => r.v).join(",")
        watch(&l, "rows ", move || {
            let rows = obj(&t.get(&k("rows"))?);
            let mut out = vec![];
            for i in 0..len(&rows)? {
                let ik = PropertyKey::index(i);
                if rows.has(&ik)? { out.push(text(&obj(&rows.get(&ik)?).get(&k("v"))?)) }
            }
            Ok(Value::with_eq(out.join(",")))
        })?;
        let t = t1.clone();
        watch(&l, "k3 ", move || obj(&t.get(&k("wide"))?).get(&k("k3")))?;
        let t = t1.clone();
        watch(&l, "wide keys ", move || Ok(num(obj(&t.get(&k("wide"))?).keys()?.len() as f64)))?;
        Ok(())
    }, None, false).unwrap();
    flush().unwrap();

    set(draft(|d| {
        let rows = obj(&d.get(&k("rows"))?);
        obj(&rows.get(&PropertyKey::index(0))?).set(&k("v"), Value::with_eq("A".to_string()))?;
        push(&rows, row(3.0, "c"))?;
        Ok(Value::undefined())
    })).unwrap();
    flush().unwrap();
    set(draft(|d| { obj(&d.get(&k("rows"))?).set(&k("length"), num(1.0))?; Ok(Value::undefined()) })).unwrap();
    flush().unwrap();
    set(draft(|d| { obj(&d.get(&k("wide"))?).set(&k("k3"), num(33.0))?; Ok(Value::undefined()) })).unwrap();
    flush().unwrap();
    set(draft(|d| {
        let w = obj(&d.get(&k("wide"))?);
        w.set(&k("k3"), num(34.0))?;
        w.set(&k("extra"), num(1.0))?;
        Ok(Value::undefined())
    })).unwrap();
    flush().unwrap();
    set(draft(|d| { obj(&d.get(&k("wide"))?).delete(&k("k0"))?; Ok(Value::undefined()) })).unwrap();
    flush().unwrap();
    let w = obj(&t.get(&k("wide")).unwrap());
    say(format!("wide k0 {} extra {}", w.has(&k("k0")).unwrap(), show(&w.get(&k("extra")).unwrap())));
    set(draft(|d| {
        let rows = obj(&d.get(&k("rows"))?);
        obj(&rows.get(&PropertyKey::index(0))?).set(&k("v"), Value::with_eq("Z".to_string()))?;
        unshift_by_splice(&rows, row(0.0, "y"))?;
        Ok(Value::undefined())
    })).unwrap();
    flush().unwrap();
    say(format!("rows {}", json(&snapshot(t.get(&k("rows")).unwrap()).unwrap())));
    say(format!("source untouched {} {}", json(&wide.get(&k("k3")).unwrap()), wide.has(&k("extra")).unwrap()));

    let want = include_str!("ref/store-arrays.out").trim_end().lines().collect::<Vec<_>>().join("\n");
    assert_eq!(log.borrow().join("\n"), want);
}
