//! (natively) End to end: builds and starts the `server` binary on a free local port, then calls each server function
//! through the native client path (port's fetch, ureq), and runs the Lazuli app in Blitz headlessly against it,
//! expecting the same texts web-check.mjs sees in Chrome. The server stops when this process does (its standard
//! input closes) and when the test ends.
#![cfg(not(limonite))]
use blitz_dom::{local_name, NodeId};
use lazuli::blitz::{headless, Host};
use serverfn::api::{add_todo, delete_todo, get_todo, list_todos, set_done, Todo};
use std::io::BufRead;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// The server process; killed when dropped (and it exits by itself when our end of its stdin closes)
struct Server(Child);
impl Drop for Server { fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); } }

/// builds the server (without the app: `--no-default-features --features server`, in a target dir of its own) and
/// starts it on port 0; returns it and its URL
fn start_server() -> (Server, String) {
    let dir = env!("CARGO_MANIFEST_DIR");
    let built = Command::new(env!("CARGO"))
        .args(["build", "--no-default-features", "--features", "server", "--bin", "server"])
        .env("CARGO_TARGET_DIR", format!("{dir}/target/server-build"))
        .current_dir(dir).status().expect("cargo build of the server");
    assert!(built.success(), "the server did not build");
    let mut child = Command::new(format!("{dir}/target/server-build/debug/server"))
        .args(["--port", "0", "--until-stdin-closes"])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit())
        .spawn().expect("start the server");
    let mut line = String::new();
    std::io::BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let url = line.trim().strip_prefix("listening on ").unwrap_or_else(|| panic!("server said {line:?}")).to_string();
    (Server(child), url)
}

fn by_class(h: &Host, class: &str) -> Vec<NodeId> {
    let d = h.read();
    let mut out = vec![];
    let mut stack = vec![d.root_node().id];
    while let Some(id) = stack.pop() {
        let n = d.get_node(id).unwrap();
        if n.attr(local_name!("class")).is_some_and(|c| c.split_whitespace().any(|x| x == class)) { out.push(id) }
        stack.extend(n.children.iter().rev().copied());
    }
    out
}
fn text(h: &Host, class: &str) -> String { by_class(h, class).first().map(|n| h.read().get_node(*n).unwrap().text_content()).unwrap_or_default() }
fn items(h: &Host) -> String {
    let ul = by_class(h, "todos")[0];
    let d = h.read();
    d.get_node(ul).unwrap().children.iter().map(|c| d.get_node(*c).unwrap().text_content()).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("|")
}
/// steps the window's loop (port's microtasks and timers: the fetches land there) until `cond` holds, for up to 10 s
fn until(h: &Host, what: &str, cond: impl Fn(&Host) -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !cond(h) {
        assert!(Instant::now() < end, "timed out waiting for {what}: status={:?} items={:?} detail={:?}", text(h, "status"), items(h), text(h, "detail"));
        headless::settle(h);
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn end_to_end() {
    let (_server, url) = start_server();
    lazuli_server::set_base_url(&url);

    // 1. the app in Blitz, as web-check.mjs drives it in Chrome
    let host = Host::new();
    let dispose = lazuli::render_into(&host, serverfn::app::app).unwrap();
    headless::layout(&host, 480, 400);
    let mut log = vec![];
    until(&host, "the first list", |h| text(h, "status") != "loading");
    log.push(text(&host, "status"));
    log.push(items(&host));
    headless::type_text(&host, by_class(&host, "new")[0], "Walk dog");
    headless::click(&host, by_class(&host, "add")[0]);
    until(&host, "the added todo", |h| text(h, "status") == "3 todos");
    log.extend([text(&host, "status"), items(&host), text(&host, "detail")]);
    headless::click(&host, by_class(&host, "add")[0]);
    until(&host, "the empty title's error", |h| text(h, "detail").starts_with("error"));
    log.push(text(&host, "detail"));
    headless::click(&host, by_class(&host, "first")[0]);
    until(&host, "todo #1", |h| text(h, "detail").starts_with('#'));
    log.push(text(&host, "detail"));
    assert_eq!(log, ["2 todos", "Buy milk|Write docs (done)", "3 todos", "Buy milk|Write docs (done)|Walk dog", "added #3", "error 400: a todo needs a title", "#1 Buy milk"]);
    dispose().unwrap();

    // 2. each function, called as app code calls it: path, query and body arguments, results and errors
    lazuli::port::test_async(async {
        let page = list_todos(1, Some(2)).await.unwrap();
        assert_eq!(page.iter().map(|t| t.id).collect::<Vec<_>>(), [1, 2], "page 1 of 2");
        assert_eq!(list_todos(2, Some(2)).await.unwrap().iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), ["Walk dog"], "page 2");
        assert_eq!(list_todos(1, None).await.unwrap().len(), 3, "limit left out");
        assert_eq!(get_todo(3).await.unwrap(), Todo { id: 3, title: "Walk dog".into(), done: false });
        assert_eq!(set_done(3, true).await.unwrap().done, true);
        assert_eq!(get_todo(3).await.unwrap().done, true);
        assert_eq!(delete_todo(3).await, Ok(()));
        let e = get_todo(3).await.unwrap_err();
        assert_eq!((e.code(), e.to_string()), (404, "error running server function: no todo #3".into()));
        assert_eq!(add_todo("  ".into()).await.unwrap_err().code(), 400);
        assert_eq!(add_todo("Read".into()).await.unwrap().id, 3);
    });
}
