//! Signals, memos and effects through the core functions, against Solid 2.0.4 itself: the scenario of
//! `tests/ref/basics.mjs`, whose output Solid printed into `tests/ref/basics.out`. Runs natively and compiled to JS.
use lazuli_signals::core::core::{computed, read, setSignal, signal, untrack};
use lazuli_signals::core::effect::{effect, EffectOptions};
use lazuli_signals::core::owner::createRoot;
use lazuli_signals::core::scheduler::flush;
use lazuli_signals::core::types::{disposable, WriteArg, N};
use port::{Func, Value};
use std::cell::RefCell;
use std::rc::Rc;

type Log = Rc<RefCell<Vec<String>>>;
fn num(n: i32) -> Value { Value::with_eq(n) }
fn show(v: &Value) -> String { if v.is_undefined() { "undefined".into() } else { v.get::<i32>().to_string() } }
fn get(n: &N) -> i32 { read(n).unwrap().get::<i32>() }
fn set(n: &N, v: i32) { setSignal(n, WriteArg::Value(num(v))).unwrap(); }
fn memo(f: impl Fn() -> i32 + 'static) -> N { computed(Func::from_rc(Rc::new(move |_| Ok(num(f())))), None).unwrap() }

#[test]
fn basics_match_solid() {
    let log: Log = Rc::default();
    let say = |s: String| log.borrow_mut().push(s);

    // const [a, setA] = createSignal(1); setA(2); a(); flush(); a()
    let a = signal(num(1), None);
    set(&a, 2);
    say(format!("read after set, before flush: {}", get(&a)));
    flush().unwrap();
    say(format!("after flush: {}", get(&a)));

    // const m = createMemo(() => b() * 2)
    let b = signal(num(1), None);
    let bb = b.clone();
    let m = memo(move || get(&bb) * 2);
    say(format!("memo: {}", get(&m)));
    set(&b, 5);
    say(format!("memo before flush: {}", get(&m)));
    flush().unwrap();
    say(format!("memo after flush: {}", get(&m)));

    // createRoot(() => { createEffect(() => b(), (v, prev) => { log; return () => log(cleanup) });
    //   createRenderEffect(() => b(), (v) => log) })
    let (l1, l2, b1, b2) = (log.clone(), log.clone(), b.clone(), b.clone());
    createRoot(move |_| {
        effect(
            Func::from_rc(Rc::new(move |_| read(&b1))),
            Func::from_rc(Rc::new(move |v: Value, prev: Value| {
                l1.borrow_mut().push(format!("effect {} prev {}", show(&v), show(&prev)));
                let (l, v) = (l1.clone(), show(&v));
                Ok(Some(disposable(move || { l.borrow_mut().push(format!("cleanup of {v}")); Ok(()) })))
            })),
            None,
            Some(EffectOptions { user: true, ..Default::default() }),
        )?;
        effect(
            Func::from_rc(Rc::new(move |_| read(&b2))),
            Func::from_rc(Rc::new(move |v: Value, _prev: Value| { l2.borrow_mut().push(format!("render effect {}", show(&v))); Ok(None) })),
            None,
            None,
        )
    }, None, false).unwrap();
    say("-- created".into());
    flush().unwrap();
    say("-- flushed".into());
    set(&b, 6);
    say("-- set 6".into());
    flush().unwrap();
    say("-- flushed".into());

    // const d = createMemo(() => { log("memo d runs"); return c() + untrack(() => b()); }); d(); setC(2); setC(3); flush()
    let c = signal(num(1), None);
    let (lc, cc, bc) = (log.clone(), c.clone(), b.clone());
    let d = memo(move || { lc.borrow_mut().push("memo d runs".into()); get(&cc) + untrack(|| read(&bc), None).unwrap().get::<i32>() });
    get(&d);
    set(&c, 2);
    set(&c, 3);
    flush().unwrap();
    say(format!("d = {}", get(&d)));

    let want = include_str!("ref/basics.out").trim_end().lines().collect::<Vec<_>>().join("\n");
    assert_eq!(log.borrow().join("\n"), want);
}
