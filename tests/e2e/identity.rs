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
