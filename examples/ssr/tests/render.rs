//! (the server) Each page's HTML: rendered from the same app the browser and Blitz run
#![cfg(feature = "server")]

#[test]
fn pages_render_to_html() {
    let home = ssr::page("/");
    // (what the client adopts: template roots carry `data-hk`, dynamic regions are between `<!--[-->` and `<!--]-->`)
    assert!(home.contains("class=\"app\">") && home.contains("<div data-hk="), "{home}");
    assert!(home.contains("<h2>Home</h2>"), "{home}");
    assert!(home.contains("<li data-hk=") && home.contains("<!--[-->milk<!--]--></li>"), "a <For> list rendered: {home}");
    // plain links, with the router's state rendered on the server (the current page's link)
    assert!(home.contains("<a href=\"/todos/3\">Todo 3</a>"), "links: {home}");
    assert!(home.contains("<a href=\"/\" data-active aria-current=\"page\">Home</a>"), "link state: {home}");
    assert!(home.contains("<button class=\"clicks\"><!--[-->0<!--]--> clicks</button>"), "a region, then text: {home}");
    assert!(!home.contains("onclick") && !home.contains("on:click"), "no event handlers in the HTML");
    let todo = ssr::page("/todos/7");
    assert!(todo.contains("<h2>Todo <!--[-->7<!--]--></h2>"), "the route for the request's path, with its parameter: {todo}");
    // a lazy route: the page lists it, so the client loads its chunk before hydrating; a page without it lists nothing
    assert!(todo.contains("<script type=\"text/plain\" id=\"lazuli-lazy\">ssr::TodoPage</script>"), "{todo}");
    assert!(!home.contains("lazuli-lazy"), "{home}");
    assert!(ssr::page("/nowhere").contains("<h2>Not found: <!--[-->/nowhere<!--]--></h2>"));
    // a page after another: nothing of the first one is left
    let again = ssr::page("/todos/3");
    assert!(again.contains("<h2>Todo <!--[-->3<!--]--></h2>") && again.matches("<h2>").count() == 1, "{again}");
}
