//! The server functions: run here with the `server` feature, HTTP calls from the client without it
use lazuli_server::{get, ServerFnError};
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

#[cfg(feature = "server")]
mod store {
    use super::Todo;
    pub fn all() -> Vec<Todo> {
        vec![
            Todo { id: 1, title: "Buy milk".into(), done: false },
            Todo { id: 2, title: "Write <docs> & tests".into(), done: true },
            Todo { id: 3, title: "Walk the dog".into(), done: false },
        ]
    }
}
