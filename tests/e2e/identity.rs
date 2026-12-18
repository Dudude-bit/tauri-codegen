use crate::helpers::{run_generate_err, run_generate_ok, Project};
use std::fs;

fn outputs(src: &str) -> (String, String, String) {
    let p = Project::with_source(src);
    let output = run_generate_ok(&p);
    (
        fs::read_to_string(p.types_out).unwrap(),
        fs::read_to_string(p.commands_out).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

#[test]
fn a_foreign_path_is_not_a_local_type_with_the_same_last_segment() {
    let (_, commands, warnings) = outputs(
        r#"
        pub struct Version { id: u32 }
        #[tauri::command] fn current() -> (Version, semver::Version) { todo!() }
    "#,
    );
    assert!(
        commands.contains("Promise<[Version, unknown]>"),
        "{commands}"
    );
    assert!(warnings.contains("semver::Version"), "{warnings}");
    let (types, commands, warnings) = outputs(
        r#"
        mod old { pub struct Version { retired: bool } }
        mod api {
            use semver::Version;
            #[tauri::command] pub fn current() -> Version { todo!() }
        }
    "#,
    );
    assert!(!types.contains("retired"), "{types}");
    assert!(commands.contains("Promise<unknown>"), "{commands}");
    assert!(warnings.contains("semver::Version"), "{warnings}");
}

#[test]
fn included_names_do_not_change_unresolved_payloads() {
    let (types, _, warnings) = outputs(
        r#"
        mod events {
            #[ts(include)] pub struct Status;
            #[ts(include)] pub enum State { New, Old }
        }
        #[serde(tag = "kind")]
        enum Change { New(other::Status) }
        struct Payload { #[serde(flatten)] state: other::State }
        #[tauri::command] fn get() -> (Change, Payload) { todo!() }
        "#,
    );
    assert!(warnings.contains("other::State"), "{warnings}");
    assert!(!warnings.contains("targets enum"), "{warnings}");
    assert!(types.contains(r#"({ kind: "New" } & unknown)"#), "{types}");
}

#[test]
fn explicit_distinct_names_disambiguate_models_with_the_same_rust_name() {
    let (types, commands, _) = outputs(
        r#"
        mod old { pub struct User { pub email: String } }
        mod new { pub struct User { pub id: u32 } }
        use old::User as OldUser;
        use new::User as NewUser;
        #[tauri::command] fn migrate(input: OldUser) -> NewUser { todo!() }
    "#,
    );
    assert!(
        types.contains("interface OldUser {\n  email: string;"),
        "{types}"
    );
    assert!(
        types.contains("interface NewUser {\n  id: number;"),
        "{types}"
    );
    assert!(
        commands.contains("migrate(input: OldUser): Promise<NewUser>"),
        "{commands}"
    );
}

#[test]
fn conflicting_imports_are_errors_even_when_the_imported_items_have_different_names() {
    for imports in [
        "use a::*; use b::*;",
        "use a::Foo as Shared; use b::Bar as Shared;",
    ] {
        let p = Project::with_source(&format!(
            r#"
            mod a {{ pub struct Foo; pub use self::Foo as Shared; }}
            mod b {{ pub struct Bar; pub use self::Bar as Shared; }}
            {imports}
            #[tauri::command] fn get() -> Shared {{ todo!() }}
        "#
        ));
        let result = run_generate_err(&p);
        let error = String::from_utf8(result.stderr).unwrap();
        assert!(
            error.contains("Shared") && error.contains("conflict"),
            "{error}"
        );
        assert!(!p.types_out.exists() && !p.commands_out.exists());
    }
}

#[test]
fn imported_command_attribute_raw_model_and_standard_glob_are_resolved() {
    let (types, commands, _) = outputs(
        r#"
        use tauri::command as ipc;
        use std::time::*;
        pub struct r#User { timeout: Duration }
        #[ipc(rename = "read-user")] fn list() -> User { todo!() }
    "#,
    );
    assert!(types.contains("interface User"), "{types}");
    assert!(
        types.contains("timeout: { secs: number; nanos: number }"),
        "{types}"
    );
    assert!(commands.contains("readUser(): Promise<User>"), "{commands}");
}

#[test]
fn diagnostics_are_stable_and_only_include_reachable_types() {
    let (_, _, warnings) = outputs(
        r#"
        struct Unused { #[ts(optional)] flag: bool }
        struct Active { #[ts(optional)] count: i32 }
        #[tauri::command] fn list(a: Zzz, b: Aaa, c: Missing) -> Active { todo!() }
    "#,
    );
    assert_eq!(warnings.matches("#[ts(optional)]").count(), 1, "{warnings}");
    assert!(
        warnings.contains("Active") && warnings.contains("count"),
        "{warnings}"
    );
    assert!(
        warnings.find("Aaa").unwrap() < warnings.find("Missing").unwrap(),
        "{warnings}"
    );
    assert!(
        warnings.find("Missing").unwrap() < warnings.find("Zzz").unwrap(),
        "{warnings}"
    );
}

#[test]
fn external_types_with_framework_names_are_not_injected() {
    let (_, commands, warnings) = outputs(
        r#"
        #[tauri::command]
        fn store(user: domain::State, win: other::Window, date: other::Date, app: app::AppHandle, events: user::Channel<u8>) {}
    "#,
    );
    assert!(
        commands.contains(
            "store(user: unknown, win: unknown, date: unknown, app: unknown, events: unknown)"
        ),
        "{commands}"
    );
    for name in [
        "domain::State",
        "other::Window",
        "other::Date",
        "app::AppHandle",
        "user::Channel",
    ] {
        assert!(warnings.contains(name), "{warnings}");
    }
}

#[test]
fn only_root_main_and_lib_files_are_crate_roots() {
    let p = Project::with_source(
        r#"
        pub mod api;
        #[tauri::command] fn f() -> (api::main::User, api::lib::Info) { todo!() }
    "#,
    );
    p.add_source("api/mod.rs", "pub mod main; pub mod lib;");
    p.add_source("api/main.rs", "pub struct User { pub name: String }");
    p.add_source("api/lib.rs", "pub struct Info { pub id: i32 }");
    let result = run_generate_ok(&p);
    assert!(
        result.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let commands = fs::read_to_string(&p.commands_out).unwrap();
    assert!(commands.contains("Promise<[User, Info]>"), "{commands}");
}

#[test]
fn competing_cfg_definitions_are_never_chosen_by_source_order() {
    let p = Project::with_source(
        r#"
        #[cfg(target_os = "windows")] struct User { id: String }
        #[cfg(not(target_os = "windows"))] struct User { name: String }
        #[tauri::command] fn get() -> User { todo!() }
    "#,
    );
    fs::write(&p.types_out, "previous").unwrap();
    let result = run_generate_err(&p);
    assert!(String::from_utf8_lossy(&result.stderr).contains("User"));
    assert_eq!(fs::read_to_string(p.types_out).unwrap(), "previous");
    assert!(!p.commands_out.exists());
}

#[test]
fn absolute_external_paths_cannot_be_resolved_as_local_modules() {
    let (types, commands, warnings) = outputs(
        r#"
        mod semver { pub struct Version { pub local: bool } }
        #[tauri::command] fn get() -> (::semver::Version, crate::semver::Version) { todo!() }
    "#,
    );
    assert!(types.contains("local: boolean"), "{types}");
    assert!(
        commands.contains("Promise<[unknown, Version]>"),
        "{commands}"
    );
    assert!(warnings.contains("semver::Version"), "{warnings}");
}

#[test]
fn globs_only_import_names_visible_to_the_requesting_module() {
    let (types, commands, warnings) = outputs(
        r#"
        mod old { pub struct User { pub retired: bool } }
        mod a { struct String { secret: bool } use crate::old::User; use tauri::State; }
        mod b { pub(super) struct User { pub id: u32 } pub(crate) struct State { pub flag: bool } }
        use a::*;
        use b::*;
        struct Local { name: String }
        mod api {
            use super::*;
            #[tauri::command] fn list(state: State) -> (String, User, Local) { todo!() }
        }
    "#,
    );
    assert!(warnings.is_empty(), "{warnings}");
    assert!(
        commands.contains("list(state: State): Promise<[string, User, Local]>"),
        "{commands}"
    );
    assert!(
        types.contains("id: number") && types.contains("name: string"),
        "{types}"
    );
    assert!(
        !types.contains("retired") && !types.contains("secret"),
        "{types}"
    );
}

#[test]
fn external_globs_do_not_authorize_a_global_fallback_to_private_sibling_types() {
    let (types, commands, warnings) = outputs(
        r#"
        mod old { pub struct User { pub retired: bool } }
        use sdk::v2::*;
        #[tauri::command] fn current() -> User { todo!() }
    "#,
    );
    assert!(warnings.contains("User"), "{warnings}");
    assert!(commands.contains("Promise<unknown>"), "{commands}");
    assert!(!types.contains("retired"), "{types}");
}

#[test]
fn distinct_aliases_follow_the_same_model_inside_nested_fields() {
    let (types, commands, _) = outputs(
        r#"
        mod old {
            pub struct User { pub id: u32 }
            pub struct Payload { pub owner: User }
        }
        mod new {
            pub struct User { pub id: String }
            pub struct Payload { pub owner: User }
        }
        use old::{User as OldUser, Payload as OldPayload};
        use new::{User as NewUser, Payload as NewPayload};
        #[tauri::command] fn get(a: OldUser, b: NewUser) -> (OldPayload, NewPayload) {todo!()}
    "#,
    );
    assert!(types.contains("OldPayload {\n  owner: OldUser;"), "{types}");
    assert!(types.contains("NewPayload {\n  owner: NewUser;"), "{types}");
    assert!(
        commands.contains("Promise<[OldPayload, NewPayload]>"),
        "{commands}"
    );
}

#[test]
fn lexical_resolution_applies_before_fallbacks_and_to_generic_defaults() {
    let (types, commands, warnings) = outputs(
        r#"
        mod semver { pub struct Version { pub local: bool } }
        mod api {
            use semver::Version;
            #[tauri::command] fn get() -> (Version, crate::semver::Version, tauri::Url) { todo!() }
        }
        mod parent {
            mod child { pub(in super::super) struct User { pub id: u32 } }
            use self::child::*;
            #[tauri::command] fn load() -> User { todo!() }
        }
        mod subtree {
            use serde::*;
            pub struct Node<T> { pub value: T, pub next: Option<Box<Self>> }
            #[tauri::command] fn root() -> Node<String> { todo!() }
        }
    "#,
    );
    assert!(
        commands.contains("Promise<[unknown, Version, string]>"),
        "{commands}"
    );
    assert!(commands.contains("load(): Promise<User>"), "{commands}");
    assert!(types.contains("next: Node<T> | null;"), "{types}");
    assert!(
        warnings.contains("semver::Version") && !warnings.contains("Self"),
        "{warnings}"
    );
}

#[test]
fn the_selected_module_alias_is_used_inside_generic_defaults() {
    let (types, _, warnings) = outputs(
        r#"
        mod old { pub struct User {pub a: u32} pub struct Payload<T=User> {pub own:T} }
        mod new { pub struct User {pub b: String} pub struct Payload<T=User> {pub own:T} }
        use old::{User as OldUser, Payload as OldPayload};
        use new::{User as NewUser, Payload as NewPayload};
        #[tauri::command] fn get(a: OldUser, b: NewUser) -> (OldPayload, NewPayload) {todo!()}
    "#,
    );
    assert!(warnings.is_empty(), "{warnings}");
    assert!(types.contains("OldPayload<T = OldUser>"), "{types}");
    assert!(types.contains("NewPayload<T = NewUser>"), "{types}");
}
