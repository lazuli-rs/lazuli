//! The server functions. With the `server` feature each runs as written (here, over an in-memory list); without it,
//! each is an HTTP call to the server, from the browser or natively.
use lazuli_server::{delete, get, post, put, ServerFnError};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Todo { pub id: u32, pub title: String, pub done: bool }

/// A page of todos (query parameters: `?page=1&limit=10`; `limit` may be left out)
#[get("/api/todos?page&limit")]
pub async fn list_todos(page: u32, limit: Option<u32>) -> Result<Vec<Todo>, ServerFnError> {
    let limit = limit.unwrap_or(20).max(1) as usize;
    let all = store::all();
    Ok(all.into_iter().skip(page.saturating_sub(1) as usize * limit).take(limit).collect())
}

/// One todo (a path parameter); 404 when there is none
#[get("/api/todos/{id}")]
pub async fn get_todo(id: u32) -> Result<Todo, ServerFnError> {
    store::all().into_iter().find(|t| t.id == id).ok_or_else(|| ServerFnError::status(404, format!("no todo #{id}")))
}

/// Adds a todo (a JSON body: `{"title": ..}`); 400 for an empty title
#[post("/api/todos")]
pub async fn add_todo(title: String) -> Result<Todo, ServerFnError> {
    let title = title.trim().to_string();
    if title.is_empty() { return Err(ServerFnError::status(400, "a todo needs a title")) }
    Ok(store::add(title))
}

/// Marks a todo done or not (path parameter and body)
#[put("/api/todos/{id}")]
pub async fn set_done(id: u32, done: bool) -> Result<Todo, ServerFnError> {
    store::update(id, |t| t.done = done).ok_or_else(|| ServerFnError::status(404, format!("no todo #{id}")))
}

/// Deletes a todo
#[delete("/api/todos/{id}")]
pub async fn delete_todo(id: u32) -> Result<(), ServerFnError> {
    if store::remove(id) { Ok(()) } else { Err(ServerFnError::status(404, format!("no todo #{id}"))) }
}

/// The server's data: a list in memory, two todos to start with
#[cfg(feature = "server")]
mod store {
    use super::Todo;
    use std::sync::{LazyLock, Mutex};
    static TODOS: LazyLock<Mutex<Vec<Todo>>> = LazyLock::new(|| Mutex::new(vec![
        Todo { id: 1, title: "Buy milk".into(), done: false },
        Todo { id: 2, title: "Write docs".into(), done: true },
    ]));
    pub fn all() -> Vec<Todo> { TODOS.lock().unwrap().clone() }
    pub fn add(title: String) -> Todo {
        let mut v = TODOS.lock().unwrap();
        let id = v.iter().map(|t| t.id).max().unwrap_or(0) + 1;
        let t = Todo { id, title, done: false };
        v.push(t.clone());
        t
    }
    pub fn update(id: u32, f: impl FnOnce(&mut Todo)) -> Option<Todo> {
        let mut v = TODOS.lock().unwrap();
        let t = v.iter_mut().find(|t| t.id == id)?;
        f(t);
        Some(t.clone())
    }
    pub fn remove(id: u32) -> bool { let mut v = TODOS.lock().unwrap(); let n = v.len(); v.retain(|t| t.id != id); v.len() != n }
}
