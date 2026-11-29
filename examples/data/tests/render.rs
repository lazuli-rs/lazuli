//! (the server) Pages rendered with their data: what the server functions return, in the HTML and in the page's
//! data for its client
#![cfg(feature = "server")]

fn page(path: &str) -> (u16, String) { let (s, b, _) = render(path); (s, b) }
fn render(path: &str) -> (u16, String, Option<String>) { tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(data::page(path, None)) }

#[test]
fn pages_render_with_their_data() {
    let (_, home) = page("/");
    assert!(home.contains("3 todos") && home.contains("Buy milk") && home.contains("Walk the dog"), "the list, loaded: {home}");
    let (status, two) = page("/todos/2");
    assert_eq!(status, 200);
    assert!(two.contains("Write &lt;docs&gt; &amp; tests") && two.contains(">done<"), "the todo, loaded and escaped: {two}");
    assert!(two.contains("<script type=\"text/plain\" id=\"lazuli-data\">[\"todo/2\"]\tok\t"), "the page carries its data: {two}");
    assert!(!two.contains("<docs>"), "no `<` from the data in the page's script: {two}");
    let (_, nine) = page("/todos/9");
    assert!(nine.contains("error: error running server function: no todo #9"), "a failed load, rendered: {nine}");
    // only the data, for an installed app: the same text the page carries
    let (status, data) = tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(data::page_data("/todos/3"));
    assert_eq!(status, 200);
    assert!(data.starts_with("[\"todo/3\"]\tok\t{") && data.contains("Walk the dog") && !data.contains("<"), "{data}");
    // nothing carries over from one page to the next
    assert!(!page("/todos/1").1.contains("todo/2"));
    // a page whose data's server function redirects: the server answers with the redirect
    assert_eq!(render("/secret"), (302, String::new(), Some("/".to_string())));
    assert_eq!(page("/").0, 200, "and the next request renders as usual");
    // (last: it adds a todo to the store the pages above read)
    a_form_without_a_script();
}

/// A form posted without a script: the server function answers with a redirect back and the outcome in a flash
/// cookie; the next page shows it (and carries it in its data, for its client)
fn a_form_without_a_script() {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap().block_on(async move {
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            tx.send(l.local_addr().unwrap()).unwrap();
            lazuli_server::axum::serve(l, lazuli_server::router()).await.unwrap();
        })
    });
    let addr = rx.recv().unwrap();
    // (the request as a browser sends it, over a plain connection: a client that follows the 303 would hide it)
    use std::io::{Read, Write};
    let mut tcp = std::net::TcpStream::connect(addr).unwrap();
    let body = "title=Plant+a+tree";
    write!(tcp, "POST /api/todos HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/x-www-form-urlencoded\r\nReferer: http://localhost/\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    let mut answer = String::new();
    tcp.read_to_string(&mut answer).unwrap();
    let head = answer.to_ascii_lowercase();
    assert!(head.starts_with("http/1.1 303"), "{answer}");
    assert!(head.contains("\r\nlocation: http://localhost/\r\n"), "{answer}");
    let set = answer.lines().find(|l| l.to_ascii_lowercase().starts_with("set-cookie:")).unwrap().splitn(2, ':').nth(1).unwrap().trim().to_string();
    assert!(set.starts_with("lazuli-flash=") && set.contains("HttpOnly"), "{set}");
    let cookie = std::cell::RefCell::new(set.split(';').next().unwrap().to_string());
    let flash = lazuli_server::flash_of(Some(&cookie.borrow()));
    assert!(flash.as_deref().is_some_and(|f| f.contains("\"url\":\"/api/todos\"") && f.contains("Plant a tree")), "{flash:?}");
    let (status, home, _) = tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(data::page("/", flash));
    assert_eq!(status, 200);
    assert!(home.contains("added #"), "the page shows the submission: {home}");
    assert!(home.contains("lazuli-router:flash"), "and carries it to its client: {home}");
}
