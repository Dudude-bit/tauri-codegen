//! Rust allows a command signature to reference a type through a fully
//! qualified path (`crate::types::User`, `super::models::Order`) or a
//! partial one (`types::User`). Before this fix the generator leaked the
//! path characters straight into TypeScript — `crate::types::User` is not
//! a valid TS type — and the `import type { … }` block came up empty
//! because the context is keyed by simple names.

use crate::helpers::{run_generate_ok, Project};

#[test]
fn jiff_dates_do_not_replace_application_types() {
    let project = Project::with_source(
        r#"
        use jiff::{Timestamp as Instant, ZonedDateTime};

        pub struct Timestamp { pub seconds: i64 }
        pub struct Event {
            pub local: Timestamp,
            pub created: jiff::Timestamp,
            pub expires: Option<Instant>,
            pub meeting: ZonedDateTime,
            pub civil: jiff::civil::DateTime,
        }

        #[tauri::command]
        fn store(time: crate::Timestamp, event: Event, now: jiff::Timestamp) -> Timestamp { todo!() }
        #[tauri::command]
        fn list() -> Result<Vec<Instant>, String> { todo!() }
        "#,
    );
    run_generate_ok(&project);
    let types = std::fs::read_to_string(&project.types_out).unwrap();
    let commands = std::fs::read_to_string(&project.commands_out).unwrap();
    assert!(types.contains("export interface Timestamp"), "{types}");
    assert!(types.contains("local: Timestamp;"), "{types}");
    assert!(types.contains("created: string;"), "{types}");
    assert!(types.contains("expires: string | null;"), "{types}");
    assert!(types.contains("meeting: string;"), "{types}");
    assert!(types.contains("civil: string;"), "{types}");
    assert!(
        commands.contains("store(time: Timestamp, event: Event, now: string): Promise<Timestamp>"),
        "{commands}"
    );
    assert!(commands.contains("list(): Promise<string[]>"), "{commands}");
}

#[test]
fn jiff_imports_are_scoped_to_their_module() {
    let project = Project::with_source(
        r#"
        mod dates {
            use jiff::*;
            use jiff::civil::DateTime as Local;
            #[tauri::command]
            fn convert(at: Timestamp, local: Local) -> ZonedDateTime { todo!() }
        }
        mod models {
            pub struct ZonedDateTime { pub zone: String }
            pub struct Pair<Timestamp> { pub item: Timestamp, pub at: jiff::Timestamp }
            #[tauri::command]
            fn read() -> Pair<ZonedDateTime> { todo!() }
        }
        "#,
    );
    run_generate_ok(&project);
    let types = std::fs::read_to_string(&project.types_out).unwrap();
    let commands = std::fs::read_to_string(&project.commands_out).unwrap();
    assert!(
        commands.contains("convert(at: string, local: string): Promise<string>"),
        "{commands}"
    );
    assert!(
        commands.contains("read(): Promise<Pair<ZonedDateTime>>"),
        "{commands}"
    );
    assert!(types.contains("export interface ZonedDateTime"), "{types}");
    assert!(types.contains("item: Timestamp;"), "{types}");
    assert!(types.contains("at: string;"), "{types}");
}

#[test]
fn jiff_module_aliases_and_local_modules() {
    let project = Project::with_source(
        r#"
        use jiff::{self as clock, Timestamp};
        mod dates {
            use super::*;
            #[tauri::command]
            fn schedule(at: Timestamp) -> clock::ZonedDateTime { todo!() }
        }
        mod app {
            mod jiff { pub struct Timestamp { pub raw: i64 } }
            use jiff::Timestamp;
            use ::jiff::Timestamp as Instant;
            #[tauri::command]
            fn local(t: jiff::Timestamp) -> ::jiff::Timestamp { todo!() }
            #[tauri::command]
            fn imported(t: Timestamp) -> Instant { todo!() }
        }
        "#,
    );
    run_generate_ok(&project);
    let commands = std::fs::read_to_string(&project.commands_out).unwrap();
    assert!(
        commands.contains("schedule(at: string): Promise<string>"),
        "{commands}"
    );
    assert!(
        commands.contains("local(t: Timestamp): Promise<string>"),
        "{commands}"
    );
    assert!(
        commands.contains("imported(t: Timestamp): Promise<string>"),
        "{commands}"
    );
}

#[test]
fn jiff_resolves_chained_imports_and_parent_files() {
    let project = Project::with_source(
        r#"
        use jiff as clock;
        use clock::{Timestamp as Instant, ZonedDateTime};
        mod commands;
        #[tauri::command]
        fn store(at: self::Instant) -> ZonedDateTime { todo!() }
        "#,
    );
    project.add_source(
        "main.rs",
        r#"
        pub struct Instant { pub seconds: i64 }
        #[tauri::command]
        fn echo(at: Instant) -> Instant { todo!() }
    "#,
    );
    project.add_source(
        "commands.rs",
        r#"
        use super::ZonedDateTime as Meeting;
        pub struct Event { pub start: super::Instant, pub stop: Meeting }
        #[tauri::command]
        fn schedule(at: super::Instant, meeting: Meeting) -> Event { todo!() }
    "#,
    );
    run_generate_ok(&project);
    let commands = std::fs::read_to_string(&project.commands_out).unwrap();
    let types = std::fs::read_to_string(&project.types_out).unwrap();
    assert!(
        commands.contains("store(at: string): Promise<string>"),
        "{commands}"
    );
    assert!(
        commands.contains("schedule(at: string, meeting: string): Promise<Event>"),
        "{commands}"
    );
    assert!(types.contains("start: string;"), "{types}");
    assert!(types.contains("stop: string;"), "{types}");
    assert!(
        commands.contains("echo(at: Instant): Promise<Instant>"),
        "{commands}"
    );
}

#[test]
fn jiff_alias_of_an_application_module_is_local() {
    let project = Project::with_source(
        r#"
        mod models {
            pub mod jiff {
                pub struct Timestamp { pub seconds: i64 }
                pub struct DateTime { pub millis: i64 }
            }
        }
        mod first {
            use crate::models::jiff as jiff;
            use jiff::Timestamp;
            #[tauri::command]
            fn local(t: Timestamp) -> jiff::Timestamp { todo!() }
        }
        mod second {
            use crate::models::jiff::{self, Timestamp};
            #[tauri::command]
            fn dated(t: Timestamp, d: jiff::DateTime) -> jiff::Timestamp { todo!() }
        }
        "#,
    );
    run_generate_ok(&project);
    let commands = std::fs::read_to_string(&project.commands_out).unwrap();
    let types = std::fs::read_to_string(&project.types_out).unwrap();
    assert!(
        commands.contains("local(t: Timestamp): Promise<Timestamp>"),
        "{commands}"
    );
    assert!(
        commands.contains("dated(t: Timestamp, d: DateTime): Promise<Timestamp>"),
        "{commands}"
    );
    assert!(types.contains("export interface DateTime"), "{types}");
}

#[test]
fn jiff_does_not_leak_from_library_to_binary_modules() {
    let project = Project::with_source(
        r#"
        use jiff::Timestamp;
        #[tauri::command]
        fn remote(at: Timestamp) -> Timestamp { todo!() }
    "#,
    );
    project.add_source(
        "main.rs",
        r#"
        pub struct Timestamp { pub seconds: i64 }
        mod commands;
        fn main() {}
    "#,
    );
    project.add_source(
        "commands.rs",
        r#"
        use super::Timestamp;
        #[tauri::command]
        fn store(at: Timestamp) -> super::Timestamp { todo!() }
    "#,
    );
    run_generate_ok(&project);
    let commands = std::fs::read_to_string(&project.commands_out).unwrap();
    let types = std::fs::read_to_string(&project.types_out).unwrap();
    assert!(
        commands.contains("remote(at: string): Promise<string>"),
        "{commands}"
    );
    assert!(
        commands.contains("store(at: Timestamp): Promise<Timestamp>"),
        "{commands}"
    );
    assert!(types.contains("export interface Timestamp"), "{types}");
}

#[test]
fn jiff_and_local_aliases_respect_the_command_module() {
    let project = Project::with_source(
        r#"
        mod models {
            pub struct Alpha { pub alpha: String }
            pub struct Beta { pub beta: i64 }
        }
        use crate::models::Alpha as Dto;
        use jiff::Timestamp as Instant;
        mod commands {
            use crate::models::Beta as Dto;
            use crate::models::Beta as Instant;
            #[tauri::command]
            fn latest(at: Instant) -> Dto { todo!() }
        }
    "#,
    );
    run_generate_ok(&project);
    let types = std::fs::read_to_string(&project.types_out).unwrap();
    assert!(types.contains("export type Dto = Beta;"), "{types}");
    assert!(types.contains("export type Instant = Beta;"), "{types}");
    assert!(!types.contains("Alpha"), "{types}");
}

#[test]
fn jiff_alias_shadowed_by_a_qualified_and_generic_import() {
    let project = Project::with_source(
        r#"
        use jiff::Timestamp as Instant;
        use jiff::ZonedDateTime as Dto;
        mod models {
            pub struct Stamp { pub seconds: i64 }
            pub struct Page<T> { pub item: T }
        }
        mod commands {
            use crate::models::{Stamp as Instant, Page as Dto};
            #[tauri::command]
            fn latest(at: self::Instant) -> Dto<u64> { todo!() }
        }
    "#,
    );
    run_generate_ok(&project);
    let types = std::fs::read_to_string(&project.types_out).unwrap();
    assert!(types.contains("export type Instant = Stamp;"), "{types}");
    assert!(types.contains("export type Dto<T> = Page<T>;"), "{types}");
}

#[test]
fn local_timestamp_reached_only_via_inline_parent() {
    let project = Project::with_source(
        r#"
        pub struct Timestamp { pub seconds: i64 }
        mod commands {
            #[tauri::command]
            fn local() -> super::Timestamp { todo!() }
        }
    "#,
    );
    run_generate_ok(&project);
    let types = std::fs::read_to_string(&project.types_out).unwrap();
    assert!(types.contains("export interface Timestamp"), "{types}");
}

#[test]
fn unused_same_named_models_do_not_replace_resolved_declarations() {
    let project = Project::with_source(
        r#"
        mod unused;
        pub struct Timestamp { pub seconds: i64 }
        #[tauri::command]
        fn from_lib() -> Timestamp { todo!() }
        mod commands {
            pub struct Config { pub label: String }
            #[tauri::command]
            fn read() -> Config { todo!() }
        }
    "#,
    );
    project.add_source(
        "main.rs",
        "pub struct Timestamp { pub display: String } fn main() {}",
    );
    project.add_source("unused.rs", "pub struct Config { pub id: i64 }");
    run_generate_ok(&project);
    let types = std::fs::read_to_string(&project.types_out).unwrap();
    assert!(types.contains("seconds: number;"), "{types}");
    assert!(types.contains("label: string;"), "{types}");
    assert!(!types.contains("display:"), "{types}");
}

#[test]
fn crate_qualified_path_in_command_signature() {
    let project = Project::with_source(
        r#"
        pub mod types {
            use serde::{Deserialize, Serialize};
            #[derive(Serialize, Deserialize)]
            pub struct User { pub id: i32 }
            #[derive(Serialize, Deserialize)]
            pub struct Order { pub n: i32 }
        }

        #[tauri::command]
        fn by_full_path(u: crate::types::User) -> Result<crate::types::Order, String> { todo!() }
        "#,
    );
    run_generate_ok(&project);
    let commands = std::fs::read_to_string(&project.commands_out).unwrap();

    assert!(
        commands.contains("u: User"),
        "`crate::types::` must not leak into arg type:\n{commands}"
    );
    assert!(
        commands.contains("Promise<Order>"),
        "return type must be simple name:\n{commands}"
    );
    assert!(
        commands.contains("invoke<Order>(\"by_full_path\""),
        "invoke<> must use simple name:\n{commands}"
    );
    assert!(
        commands.contains("import type { Order, User } from \"./types\""),
        "types must be imported — registry is keyed by simple name:\n{commands}"
    );
    assert!(
        !commands.contains("crate::") && !commands.contains("types::"),
        "no Rust path separators allowed in TS:\n{commands}"
    );
}

#[test]
fn partial_module_path_in_command_signature() {
    let project = Project::with_source(
        r#"
        pub mod types {
            use serde::{Deserialize, Serialize};
            #[derive(Serialize, Deserialize)]
            pub struct User { pub id: i32 }
        }

        #[tauri::command]
        fn by_partial(u: types::User) -> Result<types::User, String> { todo!() }
        "#,
    );
    run_generate_ok(&project);
    let commands = std::fs::read_to_string(&project.commands_out).unwrap();
    assert!(commands.contains("u: User"), "{commands}");
    assert!(commands.contains("Promise<User>"), "{commands}");
    assert!(
        commands.contains("import type { User }"),
        "User must be imported:\n{commands}"
    );
}

#[test]
fn same_type_reached_via_different_paths_is_not_a_conflict() {
    // Two commands reach the same `User` struct — one through a fully
    // qualified `crate::a::User`, the other through a plain `a::User`.
    // Both resolve to the same file. Pipeline should *not* raise a
    // conflict on the second pass (exercises the `register_resolution`
    // same-name-same-source return path).
    let project = Project::with_source(
        r#"
        pub mod a {
            use serde::{Deserialize, Serialize};
            #[derive(Serialize, Deserialize)]
            pub struct User { pub id: i32 }
        }

        #[tauri::command]
        fn first() -> Result<a::User, String> { todo!() }

        #[tauri::command]
        fn second() -> Result<crate::a::User, String> { todo!() }
        "#,
    );
    run_generate_ok(&project);
    let types = std::fs::read_to_string(&project.types_out).unwrap();
    assert_eq!(
        types.matches("export interface User").count(),
        1,
        "User must be declared exactly once:\n{types}"
    );

    let commands = std::fs::read_to_string(&project.commands_out).unwrap();
    assert!(commands.contains("Promise<User>"));
    // And the file itself mentions both commands referencing it.
    assert!(commands.contains("function first()"));
    assert!(commands.contains("function second()"));
}

#[test]
fn crate_aliased_path_still_resolves() {
    // `use crate as my_alias;` followed by `my_alias::types::User`.
    // Historically easy to miss in resolvers; our simple-name rendering
    // keeps it working as long as `User` is registered anywhere.
    let project = Project::with_source(
        r#"
        use crate as my_alias;
        pub mod types {
            use serde::{Deserialize, Serialize};
            #[derive(Serialize, Deserialize)]
            pub struct User { pub id: i32 }
        }

        #[tauri::command]
        fn fetch(u: my_alias::types::User) -> Result<my_alias::types::User, String> { todo!() }
        "#,
    );
    run_generate_ok(&project);
    let commands = std::fs::read_to_string(&project.commands_out).unwrap();
    assert!(commands.contains("u: User"), "arg type:\n{commands}");
    assert!(
        commands.contains("Promise<User>"),
        "return type:\n{commands}"
    );
    assert!(
        commands.contains("import type { User }"),
        "import:\n{commands}"
    );
    assert!(!commands.contains("my_alias"), "no alias leak:\n{commands}");
}

#[test]
fn qualified_path_with_generic_arguments() {
    // Combines path qualification with a generic type — the stripping must
    // happen on *both* the outer and the inner name.
    let project = Project::with_source(
        r#"
        pub mod types {
            use serde::{Deserialize, Serialize};
            #[derive(Serialize, Deserialize)]
            pub struct Page<T> { pub items: Vec<T> }
            #[derive(Serialize, Deserialize)]
            pub struct User { pub id: i32 }
        }

        #[tauri::command]
        fn list() -> Result<crate::types::Page<crate::types::User>, String> { todo!() }
        "#,
    );
    run_generate_ok(&project);
    let commands = std::fs::read_to_string(&project.commands_out).unwrap();
    assert!(
        commands.contains("Promise<Page<User>>"),
        "nested generic with qualified paths must resolve:\n{commands}"
    );
    assert!(
        commands.contains("import type { Page, User }"),
        "both base and arg types must be imported:\n{commands}"
    );
}
