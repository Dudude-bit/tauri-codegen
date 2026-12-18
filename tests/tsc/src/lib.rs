use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tauri::ipc::Channel as Events;
use tauri_ts_generator::TS;

#[derive(Serialize, TS)]
#[ts(include)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgress {
    pub job_id: u32,
    pub state: DownloadState,
}

#[derive(Serialize)]
#[serde(tag = "kind")]
pub enum DownloadState {
    Running { percent: u8 },
    Done,
}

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
#[serde(
    tag = "event-kind",
    content = "event-data",
    rename_all = "camelCase",
    rename_all_fields = "kebab-case"
)]
pub enum Change {
    HTTPServer {
        user_id: i32,
        r#type: String,
        time: jiff::Timestamp,
    },
    #[serde(rename = "special \"event\"")]
    Ping,
}

pub struct Record<K> {
    pub items: HashMap<K, String>,
    pub handle: Events<Change>,
}

#[tauri::command]
fn get_user(id: i32) -> Result<User, String> {
    todo!()
}

#[tauri::command]
fn get_events() -> Result<Vec<Event>, String> {
    todo!()
}

#[tauri::command]
fn dispatch(m: Msg, bag: HashMap<String, i32>) -> Result<(), String> {
    todo!()
}

#[tauri::command(rename = "post-change", rename_all = "snake_case")]
fn send(user_id: i64, r#class: Change, invoke: Timestamp) -> jiff::Timestamp {
    todo!()
}

#[tauri::command]
fn watch(data: Record<String>, on_event: Events<Change>) {}

#[derive(Serialize, Deserialize)]
pub enum Outcome {
    Done(#[serde(skip)] String),
    Other(u32, #[serde(skip)] bool),
    #[serde(untagged)]
    Raw(String),
}

pub struct Page<T = User> {
    pub data: T,
    pub next: Option<Box<Self>>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename = "message")]
pub struct Report {
    pub code: u32,
    #[serde(flatten)]
    pub labels: HashMap<String, String>,
}

pub struct Row<Page> {
    pub data: Page,
    pub meta: crate::Page,
    pub status: Result<u32, String>,
    pub done: (),
    pub report: Report,
}

#[tauri::command]
fn fetch_report(req: tauri::ipc::Request<'_>, outcome: Outcome) -> Row<String> {
    todo!()
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum ValueTree {
    Text(String),
    Children(HashMap<String, Self>),
}

#[derive(Serialize)]
#[serde(tag = "kind")]
pub enum Payload {
    Count(HashMap<String, u32>),
    Empty(()),
}

#[derive(Serialize)]
pub struct Entry(
    pub u32,
    #[serde(skip_serializing_if = "Option::is_none")] pub Option<String>,
    pub bool,
);

#[tauri::command]
fn inspect_tree(tree: ValueTree, entry: Entry) -> Payload {
    todo!()
}
