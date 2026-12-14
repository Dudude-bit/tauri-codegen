use crate::helpers::{run_generate_ok, Project};
use std::fs;

fn generate(source: &str) -> (String, String) {
    let p = Project::with_source(source);
    let output = run_generate_ok(&p);
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    (
        fs::read_to_string(p.types_out).unwrap(),
        fs::read_to_string(p.commands_out).unwrap(),
    )
}

#[test]
fn recursive_defaults_are_visible_in_models_and_reexports() {
    let (types, commands) = generate(
        r#"
        mod m {
            pub struct User { pub id: u64 }
            pub struct Node<T = User> { value: T, next: Option<Box<Self>> }
        }
        use m::Node as Tree;
        #[tauri::command] fn root() -> Tree { todo!() }
    "#,
    );
    for expected in [
        "interface User",
        "interface Node<T = User>",
        "next: Node<T> | null;",
        "type Tree<T = User> = Node<T>;",
    ] {
        assert!(types.contains(expected), "{expected} missing in {types}");
    }
    assert!(commands.contains("Promise<Tree>"), "{commands}");
}

#[test]
fn generic_parameters_do_not_hide_application_types_or_typescript_helpers() {
    let (types, _) = generate(
        r#"
        pub struct Page { id: u64 }
        pub struct Row<Page, Record> {
            data: Page, meta: crate::Page, value: Record, entries: std::collections::HashMap<String, String>,
        }
        #[tauri::command] fn read() -> Row<String, u32> { todo!() }
    "#,
    );
    for expected in [
        "Row<_Page, _Record>",
        "data: _Page;",
        "meta: Page;",
        "value: _Record;",
        "entries: Record<string, string>",
    ] {
        assert!(types.contains(expected), "{expected} missing in {types}");
    }
}

#[test]
fn channel_and_request_aliases_are_resolved_without_hiding_local_request_payloads() {
    let (types, commands) = generate(
        r#"
        use tauri::ipc::Request as Incoming;
        pub struct Request { id: u32 }
        pub type Events<T> = tauri::ipc::Channel<T>;
        pub type Progress = Events<u32>;
        #[tauri::command] fn watch(request: Incoming<'_>, data: Request, on_progress: Progress) {}
        #[tauri::command] fn details(req: tauri::ipc::Request<'_>) {}
    "#,
    );
    assert!(
        commands.contains("watch(data: Request, onProgress: "),
        "{commands}"
    );
    assert!(commands.contains("details(): Promise<void>"), "{commands}");
    assert!(
        types.contains("type WatchOnProgressChannelType = number;"),
        "{types}"
    );
}

#[test]
fn serialized_results_and_units_differ_from_command_returns() {
    let (types, commands) = generate(
        r#"
        pub struct Failure { pub message: String }
        pub struct Data { pub result: Result<u32, Failure>, pub done: (), pub nested: Option<()> }
        type RpcResult<T> = Result<T, Failure>;
        #[tauri::command] fn read() -> Result<Data, Failure> { todo!() }
        #[tauri::command] fn accept(value: Result<u32, Failure>) -> RpcResult<u32> { todo!() }
        #[tauri::command] fn empty() -> Result<(), String> { todo!() }
    "#,
    );
    assert!(
        types.contains("result: { Ok: number } | { Err: Failure };"),
        "{types}"
    );
    assert!(
        types.contains("done: null;") && types.contains("nested: null;"),
        "{types}"
    );
    assert!(commands.contains("read(): Promise<Data>"), "{commands}");
    assert!(
        commands.contains("accept(value: { Ok: number } | { Err: Failure }): Promise<number>"),
        "{commands}"
    );
    assert!(commands.contains("empty(): Promise<void>"), "{commands}");
}

#[test]
fn sparse_enum_maps_and_flattened_maps_accept_real_serialized_objects() {
    let (types, _) = generate(
        r#"
        use std::collections::HashMap;
        pub enum State { Ready, Done }
        pub struct Stats { by_state: HashMap<State, u32> }
        pub struct Data { id: u32, #[serde(flatten)] extra: HashMap<String, String> }
        #[tauri::command] fn read() -> (Data, Stats) { todo!() }
    "#,
    );
    assert!(types.contains("by_state: Partial<Record<"), "{types}");
    assert!(types.contains("Record<string, string | number>"), "{types}");
}

#[test]
fn local_representation_attributes_are_applied_after_serde_skips() {
    let (types, _) = generate(
        r#"
        #[serde(rename = "message", tag = "message-kind")]
        pub struct Data { text: String }
        pub enum Event {
            #[serde(skip)] Hidden,
            Done(#[serde(skip)] String),
            Other(u32, #[serde(skip)] bool),
            #[serde(rename(serialize = "active"))] IsActive,
            #[serde(untagged)] Raw(String)
        }
        #[tauri::command] fn read() -> (Event, Data) { todo!() }
    "#,
    );
    for expected in [
        r#""message-kind": "message";"#,
        r#"| "Done""#,
        "{ Other: [number] }",
        r#"| "active""#,
        "| string;",
    ] {
        assert!(types.contains(expected), "missing {expected} in {types}");
    }
    assert!(
        !types.contains("Hidden") && !types.contains("Raw:"),
        "{types}"
    );
}

#[test]
fn imported_jiff_adapters_keep_their_numeric_representation() {
    let (types, _) = generate(
        r#"
        use jiff::fmt::serde::timestamp::{second, millisecond::optional as millis};
        pub struct Clock {
            #[serde(with="second::required")] seconds: jiff::Timestamp,
            #[serde(with="millis")] millis: Option<jiff::Timestamp>
        }
        #[tauri::command] fn read() -> Clock { todo!() }
    "#,
    );
    assert!(types.contains("seconds: number;"), "{types}");
    assert!(types.contains("millis: number | null;"), "{types}");
}

#[test]
fn transparent_aliases_forward_bound_types_to_injected_arguments_and_results() {
    let (types, commands) = generate(
        r#"
        type Identity<T> = T;
        type Api<T, E = String> = std::result::Result<T, E>;
        type Wrapped<T> = Identity<Api<T>>;
        type Managed<'a> = Identity<tauri::State<'a, Runtime>>;
        struct Runtime { id: u32 }
        #[tauri::command] fn data(app: Managed<'_>, limit: u32) -> Wrapped<u64> { todo!() }
    "#,
    );
    assert!(
        commands.contains("data(limit: number): Promise<number>"),
        "{commands}"
    );
    assert!(!types.contains("Runtime"), "{types}");
}
