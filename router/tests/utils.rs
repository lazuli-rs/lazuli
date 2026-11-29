//! The port of `utils.ts`, natively (port's `URL` and `RegExp` engines): cases from Solid Router's `utils.spec.ts`,
//! which checks the JS build in full (harness/solid-router, `PORTED=utils`)
use lazuli_router::types::{MatchFilter, MatchFilters, SearchValue, SetSearchValue};
use lazuli_router::utils::*;
use std::rc::Rc;

#[test]
fn resolve_path() {
    assert_eq!(resolvePath("base", "/", None).as_deref(), Some("/"));
    assert_eq!(resolvePath("/base", "child", Some("/base/parent")).as_deref(), Some("/base/parent/child"));
    assert_eq!(resolvePath("/base", "child", Some("/other")).as_deref(), Some("/base/other/child"));
    assert_eq!(resolvePath("/base", "?x=1", Some("/base/page")).as_deref(), Some("/base/page?x=1"));
    assert_eq!(resolvePath("/base", "https://example.com", None), None);
}

#[test]
fn join_paths() {
    assert_eq!(joinPaths("/foo/*all", "bar"), "/foo/bar");
    assert_eq!(joinPaths("/foo/", "/bar/"), "/foo/bar/");  // (as JS: a trailing slash stays)
}

#[test]
fn matcher() {
    let m = createMatcher("/foo/:id/*rest", None, None);
    let r = m("/foo/12/a/b%2Fc").unwrap().unwrap();
    assert_eq!(r.path, "/foo/12");
    assert_eq!(r.params.get(&"id".to_string()).as_deref(), Some("12"));
    assert_eq!(r.params.get(&"rest".to_string()).as_deref(), Some("a/b/c"));
    assert!(m("/foo//12").unwrap().is_none());

    let filters = MatchFilters::new();
    filters.set("id".into(), MatchFilter::RegExp(Rc::new(port::RegExp::new(r"^\d+$", "").unwrap())));
    let m = createMatcher("/products/:id", None, Some(filters));
    assert!(m("/products/123").unwrap().is_some());
    assert!(m("/products/abc").unwrap().is_none());

    let filters = MatchFilters::new();
    filters.set("k".into(), MatchFilter::List(vec!["猫".into()]));
    let m = createMatcher("/kanji/:k", Some(false), Some(filters));
    assert!(m("/kanji/%E7%8C%AB").unwrap().is_some());
}

#[test]
fn optionals() {
    assert_eq!(expandOptionals("/foo/:x?"), ["/foo", "/foo/:x"]);
    assert_eq!(expandOptionals("/:a?/:b?/:c?"), ["", "/:a", "/:a/:b", "/:a/:b/:c"]);
    assert_eq!(expandOptionals("/foo/:x?/bar/:y?"), ["/foo/bar", "/foo/:x/bar", "/foo/bar/:y", "/foo/:x/bar/:y"]);
}

#[test]
fn search() {
    assert_eq!(mergeSearchString("", &vec![]), "");
    assert_eq!(mergeSearchString("?foo=bar", &vec![("baz".into(), SetSearchValue::One("qux".into()))]), "?foo=bar&baz=qux");
    assert_eq!(mergeSearchString("?foo=3&foo=4", &vec![("foo".into(), SetSearchValue::Many(vec!["1".into(), "2".into()]))]), "?foo=1&foo=2");
    assert_eq!(mergeSearchString("?foo=2", &vec![("foo".into(), SetSearchValue::Many(vec![]))]), "");

    let url = port::URL::new("http://localhost/?a=1&b=2&a=3", None).unwrap();
    let p = extractSearchParams(&url);
    assert_eq!(p.get(&"a".to_string()), Some(SearchValue::Many(vec!["1".into(), "3".into()])));
    assert_eq!(p.get(&"b".to_string()), Some(SearchValue::One("2".into())));
}

#[test]
fn paths() {
    assert_eq!(normalizePath("/foo/", false), "/foo/");  // (as JS: one trailing slash stays)
    assert_eq!(comparablePath("/Caf%C3%A9/?x#y"), "/caf%c3%a9");
    assert_eq!(comparablePath("/café"), "/caf%c3%a9");
    assert!(isUnderBase("/app/x", "/app") && !isUnderBase("/apple", "/app"));
    assert_eq!(plainHref("/a/b?x=1").map(|p| p.comparable), Some("/a/b".to_string()));
}

#[test]
fn memory_history() {
    use lazuli_router::routers::history::memoryHistory;
    use lazuli_router::types::{HistoryValue, LocationChange};
    use std::cell::RefCell;
    let m = memoryHistory("/");
    let seen = Rc::new(RefCell::new(vec![]));
    let s = seen.clone();
    let stop = (m.listen)(port::Func::from_rc(Rc::new(move |v: &str| { s.borrow_mut().push(v.to_string()); Ok(()) })));
    (m.history.set)(&LocationChange { value: "/a".into(), ..Default::default() }).unwrap();
    (m.history.set)(&LocationChange { value: "/b".into(), ..Default::default() }).unwrap();
    (m.back)().unwrap();
    (m.history.set)(&LocationChange { value: "/c".into(), replace: Some(true), ..Default::default() }).unwrap();
    (m.forward)().unwrap();
    stop().unwrap();
    (m.go)(-5.0).unwrap();
    assert_eq!(*seen.borrow(), ["/a", "/b", "/a", "/c", "/b"]);
    assert!(matches!((m.history.get)().unwrap(), HistoryValue::Path(p) if p == "/"));
}

#[test]
fn browser_history_is_the_browsers() {
    let e = lazuli_router::routers::history::browserHistory().err().expect("natively there is no browser");
    assert!(format!("{e:?}").contains("memoryHistory"));
}

#[test]
fn before_leave() {
    use lazuli_router::lifecycle::createBeforeLeave;
    use lazuli_router::types::{BeforeLeaveEventArgs, BeforeLeaveListener, NavigateTo};
    use std::cell::Cell;
    let b = createBeforeLeave();
    let earlier = Rc::new(Cell::new(false));
    let e2 = earlier.clone();
    let nav: lazuli_router::types::Navigator = port::Func::from_rc(Rc::new(|_, _| Ok(())));
    // (an earlier listener sees a later one's preventDefault: the event is shared)
    let seen: Rc<std::cell::RefCell<Option<BeforeLeaveEventArgs>>> = Rc::new(std::cell::RefCell::new(None));
    let s = seen.clone();
    b.subscribe(BeforeLeaveListener { listener: port::Func::from_rc(Rc::new(move |e: &BeforeLeaveEventArgs| { *s.borrow_mut() = Some(e.clone()); Ok(()) })), location: port::Value::undefined(), navigate: nav.clone() });
    let off = b.subscribe(BeforeLeaveListener { listener: port::Func::from_rc(Rc::new(move |e: &BeforeLeaveEventArgs| { e.preventDefault(); e2.set(true); Ok(()) })), location: port::Value::undefined(), navigate: nav });
    assert!(!b.confirm(NavigateTo::Path("/next".into()), None).unwrap());
    assert!(earlier.get() && seen.borrow().as_ref().unwrap().defaultPrevented());
    off();
    assert!(b.confirm(NavigateTo::Path("/next".into()), None).unwrap());
}
