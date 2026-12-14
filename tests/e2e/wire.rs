use crate::helpers::{run_generate_err, run_generate_ok, Project};
use std::fs;

fn generate(source: &str) -> (String, String) {
    let p = Project::with_source(source);
    run_generate_ok(&p);
    (
        fs::read_to_string(p.types_out).unwrap(),
        fs::read_to_string(p.commands_out).unwrap(),
    )
}

#[test]
fn serde_keys_and_strings_are_valid_typescript_literals() {
    let (types, _) = generate(
        r#"
        #[serde(rename_all = "kebab-case")]
        pub struct Details {
            pub first_name: String,
            pub r#type: String,
            #[serde(rename = "quote\"and\\slash\n")]
            pub key: bool,
        }
        #[serde(rename_all = "camelCase", rename_all_fields = "kebab-case", tag = "event-kind", content = "event-data")]
        pub enum Event {
            HTTPServer { user_id: i32 },
            #[serde(rename = "special \"event\"")]
            Ping,
            #[serde(skip)] Internal,
        }
        #[tauri::command] fn read() -> (Details, Event) { todo!() }
    "#,
    );
    for expected in [
        r#""first-name": string"#,
        "type: string;",
        r#""quote\"and\\slash\n": boolean"#,
        r#""event-kind": "hTTPServer""#,
        r#""event-data": { "user-id": number }"#,
        r#""event-kind": "special \"event\"""#,
    ] {
        assert!(types.contains(expected), "missing {expected} in {types}");
    }
    assert!(!types.contains("Internal"), "{types}");
}

#[test]
fn struct_variants_use_field_rules_and_flatten_like_structs() {
    let (types, _) = generate(
        r#"
        pub struct Extra { pub id: i32 }
        #[serde(tag = "kind", rename_all_fields = "camelCase")]
        pub enum Msg {
            #[serde(rename_all = "kebab-case")]
            User {
                #[serde(skip_serializing_if = "Option::is_none")]
                user_id: Option<String>,
                #[serde(flatten)] extra: Extra,
            },
            Plain { user_name: String }
        }
        #[tauri::command] fn read() -> Msg { todo!() }
    "#,
    );
    assert!(types.contains(r#""user-id"?: string"#), "{types}");
    assert!(types.contains("userName: string"), "{types}");
    assert!(types.contains("& Extra"), "{types}");
    assert!(!types.contains("extra: Extra"), "{types}");
}

#[test]
fn serde_optional_and_numeric_timestamp_adapters_follow_the_wire() {
    let (types, _) = generate(
        r#"
        use jiff::Timestamp;
        pub struct Record {
            #[serde(default)] pub enabled: bool,
            #[serde(skip_serializing_if = "Vec::is_empty")] pub entries: Vec<i32>,
            #[serde(with = "jiff::fmt::serde::timestamp::second::required")] pub created: Timestamp,
            #[serde(with = "jiff::fmt::serde::timestamp::millisecond::optional")] pub end: Option<Timestamp>,
            pub date: Timestamp,
            pub duration: std::time::Duration,
        }
        #[tauri::command] fn get() -> Record { todo!() }
    "#,
    );
    for want in [
        "enabled?: boolean;",
        "entries?: number[];",
        "created: number;",
        "end: number | null;",
        "date: string;",
        "duration: { secs: number; nanos: number };",
    ] {
        assert!(types.contains(want), "missing {want} in {types}");
    }
}

#[test]
fn renamed_command_and_reserved_arguments_keep_their_wire_names() {
    let (_, commands) = generate(
        r#"
        #[tauri::command(rename = "get-user", rename_all = "snake_case")]
        fn load(user_id: u64, r#class: String, invoke: bool) -> String { todo!() }
        #[tauri::command]
        fn delete(r#type: String) {}
    "#,
    );
    for expected in [
        "function getUser(userId: number, _class: string, _invoke: boolean)",
        r#"invoke<string>("get-user", { user_id: userId, class: _class, invoke: _invoke })"#,
        "function _delete(type: string)",
        r#"invoke<void>("delete", { type })"#,
    ] {
        assert!(
            commands.contains(expected),
            "missing {expected} in {commands}"
        );
    }
}

#[test]
fn a_command_collision_after_casing_fails_before_writing() {
    let p = Project::with_source(
        r#"
        #[tauri::command] fn get_user() {}
        #[tauri::command] fn getUser() {}
    "#,
    );
    let output = run_generate_err(&p);
    assert!(String::from_utf8_lossy(&output.stderr).contains("getUser"));
    assert!(!p.types_out.exists() && !p.commands_out.exists());
}

#[test]
fn unresolved_types_warn_and_produce_compilable_unknown_references() {
    let p = Project::with_source(
        r#"
        pub struct Item { pub data: Option<external::Mystery<i64>> }
        #[tauri::command] fn get(raw: Unavailable) -> Item { todo!() }
    "#,
    );
    let output = run_generate_ok(&p);
    let commands = fs::read_to_string(p.commands_out).unwrap();
    let types = fs::read_to_string(p.types_out).unwrap();
    assert!(String::from_utf8_lossy(&output.stderr).contains("Mystery"));
    assert!(types.contains("data: unknown"), "{types}");
    assert!(commands.contains("get(raw: unknown)"), "{commands}");
}

#[test]
fn channel_references_in_generic_arguments_and_fields_have_imports() {
    let (types, commands) = generate(
        r#"
        use tauri::ipc::Channel as Events;
        pub struct Bag<T> { pub item: T }
        pub struct Listener { pub handle: Events<u32> }
        #[tauri::command] fn watch(bag: Bag<tauri::ipc::Channel<String>>, listener: Listener) {}
    "#,
    );
    assert!(commands.contains("invoke, Channel"), "{commands}");
    assert!(commands.contains("Bag<Channel<string>>"), "{commands}");
    assert!(types.contains("import type { Channel }"), "{types}");
    assert!(types.contains("handle: Channel<number>"), "{types}");
}

#[test]
fn aliases_of_containers_do_not_override_application_models() {
    let (types, commands) = generate(
        r#"
        use std::vec::Vec as List;
        use std::time::Duration as Timeout;
        pub struct Channel { pub id: i32 }
        pub struct Value { pub data: bool }
        pub struct Duration { pub year: u32 }
        pub struct Container { pub timeout: Timeout, pub values: List<Value>, pub age: Duration }
        #[tauri::command] fn read(handle: Channel) -> Container { todo!() }
    "#,
    );
    for field in [
        "timeout: { secs: number; nanos: number };",
        "values: Value[];",
        "age: Duration;",
        "data: boolean;",
    ] {
        assert!(types.contains(field), "missing {field} in {types}");
    }
    assert!(commands.contains("handle: Channel"), "{commands}");
    assert!(!commands.contains("invoke, Channel"), "{commands}");
}

#[test]
fn fixed_arrays_nullable_flatten_and_generic_map_keys() {
    let (types, _) = generate(
        r#"
        pub struct Data { pub hash: [u8; 32] }
        pub struct Index<K> {
            pub entries: std::collections::HashMap<K, String>,
            #[serde(flatten)] pub extra: Option<Data>,
        }
        #[tauri::command] fn list() -> Index<i32> { todo!() }
    "#,
    );
    assert!(types.contains("hash: number[]"), "{types}");
    assert!(types.contains("Partial<Data>"), "{types}");
    assert!(
        types.contains("Record<Extract<K, string | number>, string>"),
        "{types}"
    );
}

#[test]
fn overlapping_wire_fields_and_arguments_are_rejected() {
    for source in [
        r#"struct Input { name: i32, #[serde(rename = "name")] nick: String }
            #[tauri::command] fn read(input: Input) {}"#,
        r#"#[tauri::command] fn read(user_id: u32, userId: String) {}"#,
        r#"struct ReadOnEventChannelType { id: i32 }
            #[tauri::command] fn read(on_event: tauri::ipc::Channel<ReadOnEventChannelType>) {}"#,
    ] {
        let p = Project::with_source(source);
        run_generate_err(&p);
        assert!(!p.types_out.exists() && !p.commands_out.exists());
    }
}
