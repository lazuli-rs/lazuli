//! The server functions: run here with the `server` feature, HTTP calls from the client without it
use lazuli_server::{get, post, ServerFnError};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Todo { pub id: u32, pub title: String, pub done: bool }

#[get("/api/todos")]
pub async fn list_todos() -> Result<Vec<Todo>, ServerFnError> { Ok(store::all()) }

/// One todo; 404 when there is none
#[get("/api/todos/{id}")]
pub async fn get_todo(id: u32) -> Result<Todo, ServerFnError> {
    store::all().into_iter().find(|t| t.id == id).ok_or_else(|| ServerFnError::status(404, format!("no todo #{id}")))
}

/// A new todo (an action's: the home page's form posts it); 400 without a title
#[post("/api/todos")]
pub async fn add_todo(title: String) -> Result<Todo, ServerFnError> {
    let title = title.trim().to_string();
    if title.is_empty() { return Err(ServerFnError::status(400, "a todo needs a title")) }
    // (only the list loads again after it: the todo pages showing are unchanged)
    lazuli_server::revalidate(["todos"]);
    Ok(store::add(title))
}

/// A page nobody may see: it sends the app home (on the server's render, a 302; in the app, a navigation)
#[get("/api/secret")]
pub async fn secret() -> Result<String, ServerFnError> { Err(lazuli_server::redirect("/")) }

#[cfg(feature = "server")]
mod store {
    use super::Todo;
    use std::sync::{LazyLock, Mutex};
    static TODOS: LazyLock<Mutex<Vec<Todo>>> = LazyLock::new(|| Mutex::new(vec![
        Todo { id: 1, title: "Buy milk".into(), done: false },
        Todo { id: 2, title: "Write <docs> & tests".into(), done: true },
        Todo { id: 3, title: "Walk the dog".into(), done: false },
    ]));
    pub fn all() -> Vec<Todo> { TODOS.lock().unwrap().clone() }
    pub fn add(title: String) -> Todo {
        let mut all = TODOS.lock().unwrap();
        let t = Todo { id: all.iter().map(|t| t.id).max().unwrap_or(0) + 1, title, done: false };
        all.push(t.clone());
        t
    }
}
