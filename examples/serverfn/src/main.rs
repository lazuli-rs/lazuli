//! The client app: in the browser (limonite build; the server functions call the page's origin) and in a Blitz window
//! (cargo run; they call LAZULI_SERVER_URL, by default http://127.0.0.1:3000).
fn main() {
    #[cfg(not(limonite))]
    if std::env::var("LAZULI_SERVER_URL").is_err() { lazuli_server::set_base_url("http://127.0.0.1:3000") }
    lazuli::mount(serverfn::app::app)
}
