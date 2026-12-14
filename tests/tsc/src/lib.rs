use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tauri::ipc::Channel as Events;

#[derive(Serialize, Deserialize)]
pub struct User {
    pub id: i32,
    pub name: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub user_id: i32,
    pub occurred_at: String,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", content = "data")]
pub enum Msg {
    Hello(User),
    Tick,
}

#[derive(Serialize, Deserialize)]
pub struct Timestamp {
    pub seconds: i64,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "event-kind", content = "event-data", rename_all = "camelCase", rename_all_fields = "kebab-case")]
pub enum Change {
    HTTPServer { user_id: i32, r#type: String, time: jiff::Timestamp },
    #[serde(rename = "special \"event\"")]
    Ping,
}

pub struct Record<K> {
    pub items: HashMap<K, String>,
    pub handle: Events<Change>,
}

#[tauri::command]
fn get_user(id: i32) -> Result<User, String> { todo!() }

#[tauri::command]
fn get_events() -> Result<Vec<Event>, String> { todo!() }

#[tauri::command]
fn dispatch(m: Msg, bag: HashMap<String, i32>) -> Result<(), String> { todo!() }

#[tauri::command(rename = "post-change", rename_all = "snake_case")]
fn send(user_id: i64, r#class: Change, invoke: Timestamp) -> jiff::Timestamp { todo!() }

#[tauri::command]
fn watch(data: Record<String>, on_event: Events<Change>) {}
