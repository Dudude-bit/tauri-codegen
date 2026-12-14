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

#[test]
fn a_channel_with_tauris_default_payload_is_still_a_channel() {
    let (types, commands) = generate(
        r#"
        use tauri::ipc::Channel;
        #[tauri::command] fn subscribe(ch: Channel) {}
    "#,
    );
    assert!(
        types.contains("SubscribeChChannelType = unknown;"),
        "{types}"
    );
    assert!(
        commands.contains("subscribe(ch: Channel<unknown>)"),
        "{commands}"
    );
}

#[test]
fn tagged_unit_and_map_payloads_include_the_tag_in_their_object_shape() {
    let (types, _) = generate(
        r#"
        #[serde(tag = "kind")]
        enum Payload { Count(std::collections::HashMap<String, u32>), Empty(()) }
        #[tauri::command] fn get() -> Payload { todo!() }
    "#,
    );
    assert!(
        types.contains(r#"{ kind: "Count" } & Record<string, number | "Count">"#),
        "{types}"
    );
    assert!(types.contains(r#"| { kind: "Empty" };"#), "{types}");
}

#[test]
fn phantom_markers_are_ignored_on_transparent_models() {
    let (types, _) = generate(
        r#"
        use std::marker::PhantomData;
        #[serde(transparent)] struct Id<T>(u32, std::marker::PhantomData<T>);
        #[serde(transparent)] struct Name<T> { marker: PhantomData<T>, text: String }
        #[tauri::command] fn get() -> (Id<bool>, Name<u32>) { todo!() }
    "#,
    );
    assert!(types.contains("type Id<T> = number;"), "{types}");
    assert!(types.contains("type Name<T> = string;"), "{types}");
}

#[test]
fn conditional_tuple_elements_can_be_omitted_without_a_null_placeholder() {
    let (types, _) = generate(
        r#"
        pub struct Row(u32, #[serde(skip_serializing_if = "Option::is_none")] Option<String>);
        pub enum Event {
            Row(u32, #[serde(skip_serializing_if = "Option::is_none")] Option<String>, bool)
        }
        #[tauri::command] fn get() -> (Row, Event) { todo!() }
    "#,
    );
    assert!(
        types.contains("type Row = [number, ...([] | [string])];"),
        "{types}"
    );
    assert!(
        types.contains("{ Row: [number, ...([] | [string]), boolean] }"),
        "{types}"
    );
}

#[test]
fn separate_directional_renames_keep_the_serialized_name() {
    let (types, _) = generate(
        r#"
        #[serde(rename_all(serialize = "camelCase"), rename_all(deserialize = "snake_case"))]
        struct Row {
            #[serde(rename(serialize = "out"))] #[serde(rename(deserialize = "in"))] id: u32,
            other_key: String,
        }
        #[tauri::command] fn get() -> Row { todo!() }
    "#,
    );
    assert!(
        types.contains("out: number;") && types.contains("otherKey: string;"),
        "{types}"
    );
}

#[test]
fn aliases_are_expanded_before_optional_and_flatten_rules() {
    let (types, _) = generate(
        r#"
        type Maybe<T> = Option<T>;
        type Key = String;
        struct Details { age: u32 }
        struct Info {
            name: String,
            #[serde(skip_serializing_if="Option::is_none")] count: Maybe<u32>,
            #[ts(optional)] active: Maybe<bool>,
            #[serde(default)] note: Maybe<String>,
            #[serde(flatten)] info: Maybe<Details>,
        }
        struct Meta { desc: String, #[serde(flatten)] extra: std::collections::HashMap<Key, u32> }
        #[tauri::command] fn get() -> (Info, Meta) { todo!() }
    "#,
    );
    for expected in [
        "count?: number;",
        "active?: boolean;",
        "note?: Maybe<string>;",
        "& Partial<Details>",
        "Record<string, number | string>",
    ] {
        assert!(types.contains(expected), "missing {expected} in {types}");
    }
}

#[test]
fn a_skipped_field_in_a_newtype_struct_is_still_the_serialized_value() {
    let (types, _) = generate(
        r#"
        struct Token(#[serde(skip)] String);
        #[tauri::command] fn get() -> Token { todo!() }
    "#,
    );
    assert!(types.contains("type Token = string;"), "{types}");
}

#[test]
fn recursive_string_maps_use_valid_index_signatures() {
    let (types, _) = generate(
        r#"
        #[serde(untagged)] enum Val { Text(String), Items(std::collections::BTreeMap<String,Val>) }
        #[tauri::command] fn read() -> Val {todo!()}
    "#,
    );
    assert!(types.contains("{ [key: string]: Val }"), "{types}");
}

#[test]
fn imports_are_limited_to_types_that_survive_rendering() {
    let p = Project::with_source(
        r#"
        struct User { name: String }
        #[tauri::command] fn get() -> ext::External<tauri::ipc::Channel<User>> { todo!() }
    "#,
    );
    let result = run_generate_ok(&p);
    assert!(String::from_utf8_lossy(&result.stderr).contains("External"));
    let commands = fs::read_to_string(p.commands_out).unwrap();
    assert!(commands.contains("Promise<unknown>"), "{commands}");
    assert!(
        !commands.contains("User") && !commands.contains("Channel"),
        "{commands}"
    );
    assert!(!fs::read_to_string(p.types_out)
        .unwrap()
        .contains("interface User"));
    let (_, commands) = generate("struct Orphan;");
    assert!(!commands.contains("invoke"), "{commands}");
    assert!(commands.contains("export {};"), "{commands}");
}

#[test]
fn recursive_dictionary_shapes_work_in_newtypes_and_tagged_objects() {
    let (types, _) = generate(
        r#"
        use std::collections::HashMap;
        type Name = String;
        enum Key { Foo, Bar }
        struct Nested(HashMap<String, Nested>);
        struct Bag { #[serde(flatten)] values: HashMap<Name, Bag> }
        struct Flags(HashMap<Key, Flags>);
        struct Unit;
        #[serde(tag = "kind")] enum Event { Branch(HashMap<String, Event>), Empty(Unit) }
        #[tauri::command] fn get() -> (Nested, Bag, Flags, Event) { todo!() }
    "#,
    );
    for expected in [
        "type Nested = { [key: string]: Nested };",
        "type Bag = { [key: string]: Bag };",
        "type Flags = { [K in Extract<Key, string | number>]?: Flags };",
        r#"{ [key: string]: Event | "Branch" }"#,
        r#"| { kind: "Empty" };"#,
    ] {
        assert!(types.contains(expected), "missing {expected} in {types}");
    }
}

#[test]
fn public_parser_retains_the_array_shape_of_a_reduced_tuple_variant() {
    use tauri_ts_generator::{
        config::NamingConfig,
        generator::{types_gen::generate_types_file, GeneratorContext},
        parser::{parse_types, ParseOptions},
    };
    let parsed = parse_types(
        "#[derive(serde::Serialize)] enum E { Other(u32, #[serde(skip)] bool) }",
        std::path::Path::new("model.rs"),
        ParseOptions::SOURCE,
    )
    .unwrap();
    let mut ctx = GeneratorContext::new(NamingConfig::default());
    ctx.register_enum("E");
    let types = generate_types_file(&[], &parsed.enums, &[], &ctx);
    assert!(types.contains("{ Other: [number] }"), "{types}");
}
