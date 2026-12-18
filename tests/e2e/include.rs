use crate::helpers::{assert_contains, run_generate_err, run_generate_ok, Project};
use std::fs;

#[test]
fn event_only_project_exports_marked_models_and_their_dependencies() {
    let p = Project::with_source(
        r#"
        mod events;
        struct State { unrelated: bool }
        #[derive(TS)] struct Internal { #[ts(include)] field: i32 }
        #[derive(TS)] enum Hidden { #[ts(include)] Variant }
        #[derive(TS)] #[ts(include = false)] struct Disabled;
        #[derive(TS)] #[ts(include(other))] struct Other;
        "#,
    );
    p.add_source(
        "events.rs",
        r#"
        pub struct State { pub status: String }
        type Snapshot = State;

        #[derive(Serialize, TS)]
        #[ts(include)]
        #[serde(rename_all = "camelCase")]
        pub struct Progress<T = Snapshot> {
            pub job_id: u32,
            pub detail: T,
            #[ts(optional)] pub total: Option<u32>,
            pub next: Option<Box<Self>>,
        }

        #[derive(Serialize, TS)]
        #[ts(include,)]
        #[serde(tag = "kind", content = "data")]
        enum Changed { Started, Done(State) }
        "#,
    );
    run_generate_ok(&p);
    let types = fs::read_to_string(&p.types_out).unwrap();
    for fragment in [
        "export interface Progress<T = Snapshot>",
        "jobId: number",
        "total?: number",
        "next: Progress<T> | null",
        "export type Changed",
        "data: State",
        "export type Snapshot = State;",
        "status: string",
    ] {
        assert_contains(&types, fragment);
    }
    for unrelated in ["unrelated", "Internal", "Hidden", "Disabled", "Other"] {
        assert!(!types.contains(unrelated), "{types}");
    }
    assert_eq!(
        types.matches("export interface State").count(),
        1,
        "{types}"
    );
    let commands = fs::read_to_string(&p.commands_out).unwrap();
    assert!(commands.trim_end().ends_with("export {};"), "{commands}");
}

#[test]
fn commands_and_explicit_exports_share_a_single_declaration() {
    let p = Project::with_source(
        r#"
        mod events {
            #[derive(TS)] #[ts(include)] pub struct Update { pub value: i32 }
            #[derive(TS)] #[ts(include)] pub struct Heartbeat(pub String);
        }
        use events::Update as Message;
        #[tauri::command] fn latest() -> Message { todo!() }
        "#,
    );
    run_generate_ok(&p);
    let types = fs::read_to_string(&p.types_out).unwrap();
    assert_eq!(
        types.matches("export interface Update").count(),
        1,
        "{types}"
    );
    assert_contains(&types, "export type Message = Update;");
    assert_contains(&types, "export type Heartbeat = string;");
    let commands = fs::read_to_string(&p.commands_out).unwrap();
    assert_contains(&commands, "Promise<Message>");
    assert!(!commands.contains("Heartbeat"), "{commands}");
}

#[test]
fn path_attributes_bind_events_and_their_dependencies_to_the_declared_module() {
    let p = Project::with_source(
        r#"
        #[path = "models/event.rs"] mod event;
        #[ts(include)] pub struct Update { pub data: event::Body }
        #[tauri::command] fn latest() -> event::Message { todo!() }
    "#,
    );
    p.add_source(
        "models/event.rs",
        r#"
        #[path = "../content.rs"] mod nested;
        pub struct Body { pub bytes: nested::Bytes }
        #[ts(include)] pub struct Message { pub body: Body }
    "#,
    );
    p.add_source("content.rs", "pub type Bytes = u32;");
    let result = run_generate_ok(&p);
    let types = fs::read_to_string(p.types_out).unwrap();
    assert_contains(&types, "data: Body");
    assert_contains(&types, "bytes: Bytes");
    assert_contains(&types, "export type Bytes = number");
    let commands = fs::read_to_string(p.commands_out).unwrap();
    assert_contains(&commands, "Promise<Message>");
    assert!(
        result.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn conflicts_with_explicit_exports_leave_existing_files_intact() {
    let p = Project::with_source(
        r#"
        mod events { #[derive(TS)] #[ts(include)] pub struct Status { pub text: String } }
        struct Status { code: u32 }
        #[tauri::command] fn get() -> Status { todo!() }
        "#,
    );
    fs::write(&p.types_out, "previous types").unwrap();
    fs::write(&p.commands_out, "previous commands").unwrap();
    let result = run_generate_err(&p);
    assert_contains(&String::from_utf8_lossy(&result.stderr), "Status");
    assert_eq!(fs::read_to_string(p.types_out).unwrap(), "previous types");
    assert_eq!(
        fs::read_to_string(p.commands_out).unwrap(),
        "previous commands"
    );
}
