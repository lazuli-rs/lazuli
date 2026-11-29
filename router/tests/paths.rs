//! The typed paths' runtime (`paths.rs`), natively: `factory.spec`'s paths cases (which check the JS build in full,
//! harness/solid-router, `PORTED=..,paths`)
use lazuli_router::paths::{createPathsProxy, encodeParam};
use lazuli_router::types::{NavigateTo, SetSearchValue};
use port::Func;
use std::rc::Rc;

#[test]
fn builds_segments_params_and_terminates() {
    let paths = createPathsProxy(None, "");
    assert_eq!(paths.to_href(), "/");
    assert_eq!(paths.segment("about").to_href(), "/about");
    assert_eq!(paths.segment("users").param(2).to_href(), "/users/2");
    assert_eq!(paths.segment("users").param(2).segment("settings").to_string(), "/users/2/settings");
    assert_eq!(paths.segment("files").param("a b").to_href(), "/files/a%20b");
    assert_eq!(encodeParam("a/b c"), "a/b%20c");
}

#[test]
fn terminates_with_a_search_and_a_hash() {
    let paths = createPathsProxy(None, "");
    let tab = vec![("tab".to_string(), SetSearchValue::One("x".into()))];
    assert_eq!(paths.segment("users").param(2).search(&tab, None), "/users/2?tab=x");
    assert_eq!(paths.segment("users").param(2).search(&tab, Some("comments")), "/users/2?tab=x#comments");
    assert_eq!(paths.segment("about").search(&vec![("q".to_string(), SetSearchValue::None)], None), "/about");
}

#[test]
fn render_path_and_base_aware() {
    let hash = createPathsProxy(Some(Func::from_rc(Rc::new(|p: &str| format!("#{p}")))), "");
    let settings = hash.segment("users").param(2).segment("settings");
    assert_eq!(settings.to_href(), "#/users/2/settings");
    // the brand: the logical path, which navigation routes
    assert_eq!(settings.href(), "/users/2/settings");
    assert!(matches!(NavigateTo::from(&settings), NavigateTo::Path(p) if p == "/users/2/settings"));
    assert_eq!(hash.to_href(), "#/");
    assert_eq!(createPathsProxy(None, "/app").segment("about").to_href(), "/app/about");
}
