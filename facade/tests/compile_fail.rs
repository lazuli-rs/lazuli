//! A component's props are checked at compile time: a missing required prop, missing required children, and an
//! unknown prop are compile errors whose messages name the prop (`tests/compile-fail/*.stderr`). After changing a
//! message on purpose: `TRYBUILD=overwrite cargo +stable test --test compile_fail`, then read the new `.stderr` files.
#![cfg(not(limonite))]
#[test]
fn props_are_checked_at_compile_time() {
    let t = trybuild::TestCases::new();
    t.compile_fail("tests/compile-fail/*.rs");
}
