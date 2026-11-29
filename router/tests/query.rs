//! Solid Router's `test/data/query.spec.ts` and `query-stale-write.spec.ts`, natively. The TS's specs mock the
//! routing module (`vi.mock("../../src/routing.js")`), which can't reach the port's: here the reads run outside an
//! owner, where `query` asks no router, and intents come from the port's preload intent. Not here: the server-function
//! GET declarations (Lazuli's server functions are its own: router/PORTING.md) and the dev tier's primitive names.
use lazuli::signals::core::r#async::Flight;
use lazuli::signals::core::R;
use lazuli_router::data::query::*;
use port::{test_async, Func, Promise, Resolvers, Value};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

fn num(n: f64) -> Value { Value::with_eq(n) }
fn text(s: &str) -> Value { Value::with_eq(s.to_string()) }
fn json(s: &str) -> Value { port::json::parse(s).unwrap() }
fn resolved(v: Value) -> Value { Value::new(Flight::Promise(Promise::resolve(v))) }
/// a query of an async function counting its calls
fn counting(name: &str, f: impl Fn(&[Value], u32) -> Value + 'static) -> (CachedFunction, Rc<Cell<u32>>) {
    let n = Rc::new(Cell::new(0));
    let c = n.clone();
    (query(Func::from_rc(Rc::new(move |args: &[Value]| -> R<Value> { c.set(c.get() + 1); Ok(resolved(f(args, c.get()))) })), name), n)
}
/// `await v`
async fn wait(v: Value) -> Value {
    if v.is::<Flight>() { if let Flight::Promise(p) = v.get::<Flight>() { return p.await.unwrap() } }
    v
}
fn s(v: &Value) -> String { v.as_string().unwrap() }
fn keys(k: &[&str]) -> Vec<String> { k.iter().map(|k| k.to_string()).collect() }

#[test]
fn creates_a_cached_function() {
    queryClear().unwrap();
    let (q, _) = counting("testQuery", |_, _| text("x"));
    assert_eq!(q.key, "testQuery");
    assert_eq!(q.keyFor(&[num(123.0)]).unwrap(), "testQuery[123]");
}

#[test]
fn caches_results_and_arguments_apart() {
    test_async(async {
        queryClear().unwrap();
        let (q, n) = counting("testQuery", |a, _| text(&format!("data-{}", a[0].get::<f64>())));
        assert_eq!(s(&wait(q.call(&[num(123.0)]).unwrap()).await), "data-123");
        assert_eq!(s(&wait(q.call(&[num(123.0)]).unwrap()).await), "data-123");
        assert_eq!(n.get(), 1);
        assert_eq!(s(&wait(q.call(&[num(456.0)]).unwrap()).await), "data-456");
        assert_eq!(n.get(), 2);
    });
}

#[test]
fn caches_own_proto_arguments_apart() {
    test_async(async {
        queryClear().unwrap();
        let (q, n) = counting("prototypeQuery", |a, _| text(&port::json::stringify(&a[0]).unwrap().unwrap()));
        let (first, second) = (json(r#"{"__proto__":"a"}"#), json(r#"{"__proto__":"b"}"#));
        assert_eq!(s(&wait(q.call(&[first.clone()]).unwrap()).await), r#"{"__proto__":"a"}"#);
        assert_eq!(s(&wait(q.call(&[second.clone()]).unwrap()).await), r#"{"__proto__":"b"}"#);
        assert_eq!(s(&wait(q.call(&[json("{}")]).unwrap()).await), "{}");
        assert_eq!(s(&wait(q.call(&[json(r#"{"__proto__":"a"}"#)]).unwrap()).await), r#"{"__proto__":"a"}"#);
        assert_eq!(n.get(), 3);
        assert_ne!(q.keyFor(&[first.clone()]).unwrap(), q.keyFor(&[second]).unwrap());
        assert_ne!(q.keyFor(&[first]).unwrap(), q.keyFor(&[json("{}")]).unwrap());
    });
}

#[test]
fn get_set_delete_clear() {
    test_async(async {
        queryClear().unwrap();
        let (q, _) = counting("testQuery", |a, _| text(&format!("data-{}", a[0].get::<f64>())));
        wait(q.call(&[num(123.0)]).unwrap()).await;
        assert_eq!(s(&queryGet("testQuery[123]").unwrap()), "data-123");
        assert!(queryGet("nonexistent").is_err());

        querySet("testKey", text("test value")).unwrap();
        assert_eq!(s(&queryGet("testKey").unwrap()), "test value");
        let (o, _) = counting("orig", |_, _| text("original"));
        wait(o.call(&[]).unwrap()).await;
        querySet("orig[]", text("updated")).unwrap();
        assert_eq!(s(&queryGet("orig[]").unwrap()), "updated");

        queryDelete("orig[]").unwrap();
        assert!(queryGet("orig[]").is_err());
        queryClear().unwrap();
        assert!(queryGet("testQuery[123]").is_err());
        assert!(queryGet("testKey").is_err());
    });
}

#[test]
fn revalidates() {
    test_async(async {
        queryClear().unwrap();
        let (q1, n1) = counting("query1", |_, n| text(&format!("data1-{n}")));
        let (q2, n2) = counting("query2", |_, n| text(&format!("data2-{n}")));
        let (q3, n3) = counting("query3", |_, n| text(&format!("data3-{n}")));
        for q in [&q1, &q2, &q3] { wait(q.call(&[]).unwrap()).await; }
        // everything
        revalidate(None, true).unwrap();
        assert_eq!(s(&wait(q1.call(&[]).unwrap()).await), "data1-2");
        assert_eq!(n1.get(), 2);
        for q in [&q2, &q3] { wait(q.call(&[]).unwrap()).await; }
        assert_eq!((n1.get(), n2.get(), n3.get()), (2, 2, 2));
        // one key
        revalidate(Some(&keys(&[&q2.key])), true).unwrap();
        for q in [&q1, &q2, &q3] { wait(q.call(&[]).unwrap()).await; }
        assert_eq!((n1.get(), n2.get(), n3.get()), (2, 3, 2));
        // several
        revalidate(Some(&keys(&[&q1.key, &q3.key])), true).unwrap();
        for q in [&q1, &q2, &q3] { wait(q.call(&[]).unwrap()).await; }
        assert_eq!((n1.get(), n2.get(), n3.get()), (3, 3, 3));
    });
}

#[test]
fn revalidate_forces_a_miss_at_once() {
    // (#497) a same-tick refetch must still see the cache miss
    test_async(async {
        queryClear().unwrap();
        let (q, n) = counting("testQuery", |_, n| text(&format!("data-{n}")));
        assert_eq!(s(&wait(q.call(&[]).unwrap()).await), "data-1");
        revalidate(Some(&keys(&[&q.key])), true).unwrap();
        assert_eq!(s(&wait(q.call(&[]).unwrap()).await), "data-2");
        assert_eq!(n.get(), 2);
    });
}

#[test]
fn cache_key_op() {
    test_async(async {
        queryClear().unwrap();
        let (q1, _) = counting("query1", |_, _| text("data1"));
        let (q2, _) = counting("query2", |_, _| text("data2"));
        let (q3, _) = counting("other", |_, _| text("data3"));
        for q in [&q1, &q2, &q3] { wait(q.call(&[]).unwrap()).await; }
        wait(q1.call(&[num(2.0)]).unwrap()).await;
        let count = |k: Option<&[String]>| { let mut n = 0; cacheKeyOp(k, |_| { n += 1; Ok(()) }).unwrap(); n };
        assert_eq!(count(None), 4);
        assert_eq!(count(Some(&keys(&["other"]))), 1);
        assert_eq!(count(Some(&keys(&[&q1.key, &q2.key]))), 3);
        // (a key prefix-matches: query1's entries for every argument)
        assert_eq!(count(Some(&keys(&[&q1.key]))), 2);
    });
}

#[test]
fn hash_key() {
    let hk = |a: &str| { let arr = json(a); let o = port::Object::from_value(&arr).unwrap(); let n = o.get(&port::PropertyKey::str("length")).unwrap().get::<f64>() as usize;
        hashKey(&(0..n).map(|i| o.get(&port::PropertyKey::str(&i.to_string())).unwrap()).collect::<Vec<_>>()).unwrap() };
    assert_eq!(hk(r#"[1,"test",{"key":"value"}]"#), hk(r#"[1,"test",{"key":"value"}]"#));
    assert_ne!(hk(r#"[1,"test"]"#), hk(r#"[2,"test"]"#));
    assert_eq!(hk(r#"[{"b":2,"a":1}]"#), hk(r#"[{"a":1,"b":2}]"#));
    assert_eq!(hk(r#"[{"outer":{"b":2,"a":1}}]"#), hk(r#"[{"outer":{"a":1,"b":2}}]"#));
    assert_eq!(hk("[[1,2,3]]"), hk("[[1,2,3]]"));
    assert_ne!(hk("[[1,2,3]]"), hk("[[3,2,1]]"));
    assert_eq!(hashKey(&[]).unwrap(), "[]");
    // own `__proto__` values are kept
    assert_eq!(hk(r#"[{"__proto__":"a"}]"#), r#"[{"__proto__":"a"}]"#);
    assert_eq!(hk(r#"[{"__proto__":null}]"#), r#"[{"__proto__":null}]"#);
    assert_eq!(hk(r#"[{"__proto__":{"b":2,"a":1}}]"#), r#"[{"__proto__":{"a":1,"b":2}}]"#);
    assert_eq!(hk(r#"[{"__proto__":[{"b":2,"a":1}]}]"#), r#"[{"__proto__":[{"a":1,"b":2}]}]"#);
    assert_eq!(hk(r#"[{"outer":{"z":1,"__proto__":"a"}}]"#), r#"[{"outer":{"__proto__":"a","z":1}}]"#);
    assert_eq!(hk(r#"[{"outer":{"__proto__":"a","z":1}}]"#), r#"[{"outer":{"__proto__":"a","z":1}}]"#);
    // a null-prototype object hashes as an ordinary one
    let o = port::Object::create(None);
    o.set(&port::PropertyKey::str("z"), num(1.0)).unwrap();
    o.set(&port::PropertyKey::str("__proto__"), text("a")).unwrap();
    assert_eq!(hashKey(&[o.to_value()]).unwrap(), r#"[{"__proto__":"a","z":1}]"#);
    assert_eq!(hk(r#"[{"b":2,"a":1},[3,{"z":2,"a":1}],null]"#), r#"[{"a":1,"b":2},[3,{"a":1,"z":2}],null]"#);
}

/// a promise this test settles
fn deferred() -> (Value, Resolvers<Value>) {
    let slot: Rc<RefCell<Option<Resolvers<Value>>>> = Rc::new(RefCell::new(None));
    let s2 = slot.clone();
    let p = Promise::new(move |r| *s2.borrow_mut() = Some(r));
    let r = slot.borrow_mut().take().unwrap();
    (Value::new(Flight::Promise(p)), r)
}

#[test]
fn a_superseded_fetch_does_not_overwrite_the_newer_value() {
    test_async(async {
        queryClear().unwrap();
        let calls: Rc<RefCell<Vec<Resolvers<Value>>>> = Rc::new(RefCell::new(vec![]));
        let c = calls.clone();
        let q = query(Func::from_rc(Rc::new(move |_: &[Value]| -> R<Value> { let (p, r) = deferred(); c.borrow_mut().push(r); Ok(p) })), "race");
        let first = q.call(&[]).unwrap();
        revalidate(Some(&keys(&[&q.key])), true).unwrap();
        let second = q.call(&[]).unwrap();
        assert_eq!(calls.borrow().len(), 2);
        calls.borrow()[1].resolve(text("new"));
        assert_eq!(s(&wait(second).await), "new");
        calls.borrow()[0].resolve(text("old"));
        wait(first).await;
        assert_eq!(s(&queryGet(&q.keyFor(&[]).unwrap()).unwrap()), "new");
    });
}

#[test]
fn query_set_during_a_fetch_is_not_overwritten() {
    test_async(async {
        queryClear().unwrap();
        let (p, r) = deferred();
        let q = query(Func::from_rc(Rc::new(move |_: &[Value]| -> R<Value> { Ok(p.clone()) })), "raceSet");
        let read = q.call(&[]).unwrap();
        querySet(&q.keyFor(&[]).unwrap(), text("set-value")).unwrap();
        r.resolve(text("fetched-before-set"));
        wait(read).await;
        assert_eq!(s(&queryGet(&q.keyFor(&[]).unwrap()).unwrap()), "set-value");
    });
}

#[test]
fn revalidate_keys() {
    assert_eq!(readRevalidateKeys("a,b"), Some(keys(&["a", "b"])));
    assert_eq!(readRevalidateKeys("a,*"), None);
    assert_eq!(readRevalidateKeys(""), Some(keys(&[""])));
    assert!(!matchKey("user[1]", &keys(&[""])));
    assert!(matchKey("user[1]", &keys(&["user"])));
}
