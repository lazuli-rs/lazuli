//! (the server) Pages rendered with their data: what the server functions return, in the HTML and in the page's
//! data for its client
#![cfg(feature = "server")]

fn page(path: &str) -> (u16, String) { let (s, b, _) = render(path); (s, b) }
fn render(path: &str) -> (u16, String, Option<String>) { tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(data::page(path)) }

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
}
