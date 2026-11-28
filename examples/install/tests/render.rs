//! (the server) What a browser that has not installed the app gets: the layout on every page, the prompts where the
//! gated parts go; and the page without content for the installed app
#![cfg(feature = "server")]

#[test]
fn gated_parts_render_their_prompts() {
    let home = install::page("/", false).1;
    assert!(home.contains("<nav") && home.contains("Sidebar") && home.contains("not installed"), "{home}");
    assert!(home.contains("Charts come with the installed app") && !home.contains("MARKER_CHART"), "a gated widget: {home}");
    let editor = install::page("/editor", false).1;
    assert!(editor.contains("<nav") && editor.contains("Sidebar"), "a typed URL of a gated page has the layout: {editor}");
    assert!(editor.contains("The editor needs the app installed") && !editor.contains("MARKER_EDITOR"), "{editor}");
    let sync = install::page("/sync", false).1;
    assert!(sync.contains("Folder sync is in the desktop app") && !sync.contains("MARKER_NATIVE_ONLY"), "{sync}");
    // a page only handhelds have: on the web no link, and its URL is the app's not-found page, with a 404
    assert!(!home.contains("/scanner"), "{home}");
    let (status, scanner) = install::page("/scanner", false);
    assert_eq!(status, 404, "{scanner}");
    assert!(scanner.contains("<h2>Not found</h2>") && scanner.contains("Sidebar") && !scanner.contains("MARKER_SCANNER"), "{scanner}");
    assert_eq!(install::page("/editor", false).0, 200);
    // a condition only the client can answer: the server renders the fallback (and says it does not know the OS)
    let devices = install::page("/devices", false).1;
    assert!(devices.contains("No Bluetooth here") && !devices.contains("MARKER_DEVICES"), "{devices}");
    assert!(home.contains("Running on unknown, location unavailable"), "{home}");
    let empty = install::page("/editor", true).1;
    assert!(empty.contains("<div id=app></div>") && !empty.contains("data-hk"), "{empty}");
}
