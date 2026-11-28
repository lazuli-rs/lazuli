//! `merge()` / `omit()` over plain objects (store/utils.rs), against what Solid's views answer for the same JS.
use lazuli_signals::store::utils::{hasStaticKeys, isStatic, merge, mergeSources, omit, omitBy, sourceOwners, PropsSource};
use port::{Func, Object, PropertyKey, Value};
use std::rc::Rc;

fn k(s: &str) -> PropertyKey { PropertyKey::str(s) }
fn obj(pairs: &[(&str, f64)]) -> Object {
    let o = Object::new();
    for (key, v) in pairs { o.set(&k(key), Value::with_eq(*v)).unwrap(); }
    o
}
fn src(o: &Object) -> PropsSource { PropsSource::Value(o.to_value()) }
fn names(ks: &[PropertyKey]) -> String { ks.iter().map(|k| k.as_str().unwrap()).collect::<Vec<_>>().join(" ") }
fn num(o: &Object, key: &str) -> f64 { o.get(&k(key)).unwrap().to_number() }

// const a = { x: 1, y: 2 }, b = { y: 3, z: 4 }; const m = merge(a, b);
// m.x, m.y, m.z → 1 3 4; "z" in m → true, "w" in m → false; Object.keys(m) → x y z; b.z = 5 → m.z 5 (a live view)
#[test]
fn merge_reads_the_last_source() {
    let (a, b) = (obj(&[("x", 1.0), ("y", 2.0)]), obj(&[("y", 3.0), ("z", 4.0)]));
    let m = Object::from_value(&merge(&[src(&a), src(&b)]).unwrap()).unwrap();
    assert_eq!((num(&m, "x"), num(&m, "y"), num(&m, "z")), (1.0, 3.0, 4.0));
    assert!(m.has(&k("z")).unwrap() && !m.has(&k("w")).unwrap());
    assert_eq!(names(&m.keys().unwrap()), "x y z");
    b.set(&k("z"), Value::with_eq(5.0)).unwrap();
    assert_eq!(num(&m, "z"), 5.0);
    // writes are no-ops; one source comes back as is; falsy sources are skipped
    m.set(&k("x"), Value::with_eq(9.0)).unwrap();
    assert_eq!(num(&m, "x"), 1.0);
    assert!(Object::from_value(&merge(&[src(&a)]).unwrap()).unwrap().same(&a));
    assert!(Object::from_value(&merge(&[PropsSource::Value(Value::undefined()), src(&a)]).unwrap()).unwrap().same(&a));
    assert_eq!(mergeSources(&m.to_value()).unwrap().unwrap().len(), 2);
}

// many reads build the key table; the answers stay the same
#[test]
fn merge_table_after_many_reads() {
    let (a, b) = (obj(&[("x", 1.0)]), obj(&[("y", 2.0)]));
    let m = Object::from_value(&merge(&[src(&a), src(&b)]).unwrap()).unwrap();
    for _ in 0..40 { assert_eq!((num(&m, "x"), num(&m, "y")), (1.0, 2.0)); }
    assert!(m.get(&k("nope")).unwrap().is_undefined());
    assert!(hasStaticKeys(&m).unwrap() && isStatic(&m, &k("x")).unwrap());
}

// const o = omit({ a: 1, b: 2, c: 3 }, "b"); Object.keys(o) → a c; o.b → undefined; "b" in o → false
// omit(o, "c") folds into one view: keys → a; omit by predicate k => k === "a": keys → b c
#[test]
fn omit_hides_keys() {
    let p = obj(&[("a", 1.0), ("b", 2.0), ("c", 3.0)]);
    let o = omit(&src(&p), vec![k("b")]).unwrap();
    assert_eq!(names(&o.keys().unwrap()), "a c");
    assert!(o.get(&k("b")).unwrap().is_undefined() && !o.has(&k("b")).unwrap());
    let o2 = omit(&PropsSource::Value(o.to_value()), vec![k("c")]).unwrap();
    assert_eq!(names(&o2.keys().unwrap()), "a");
    let o3 = omitBy(&src(&p), Func::from_rc(Rc::new(|key: &PropertyKey| Ok(key.as_str().as_deref() == Some("a"))))).unwrap();
    assert_eq!(names(&o3.keys().unwrap()), "b c");
}

// merge(omit(a, "x"), b): the omit's filter applies to its own entry only — a's x hidden, b's x kept
// merge(omit(merge(a, b), "y")): owners walk in merged order
#[test]
fn omit_inside_merge() {
    let (a, b) = (obj(&[("x", 1.0), ("y", 2.0)]), obj(&[("z", 3.0)]));
    let m = Object::from_value(&merge(&[PropsSource::Value(omit(&src(&a), vec![k("x")]).unwrap().to_value()), src(&b)]).unwrap()).unwrap();
    assert_eq!(names(&m.keys().unwrap()), "y z");
    assert!(m.get(&k("x")).unwrap().is_undefined());
    let ab = merge(&[src(&a), src(&b)]).unwrap();
    let o = omit(&PropsSource::Value(ab), vec![k("y")]).unwrap();
    let (mut keys, mut owners) = (vec![], vec![]);
    sourceOwners(&o, &mut keys, &mut owners).unwrap();
    assert_eq!(names(&keys), "x z");
    assert!(owners[0].same(&a) && owners[1].same(&b));
}
