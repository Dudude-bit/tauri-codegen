use crate::helpers::{run_generate_err, run_generate_ok, Project};
use std::fs;

#[test]
fn an_explicit_expansion_failure_preserves_existing_files() {
    let p = Project::with_source("macro_commands!();");
    let config = p.root().join("tauri-codegen.toml");
    let contents = fs::read_to_string(&config).unwrap().replace(
        "[input]",
        "[input]\nuse_cargo_expand = true\ncargo_manifest = 'absent/Cargo.toml'",
    );
    fs::write(config, contents).unwrap();
    fs::write(&p.types_out, "old metadata").unwrap();
    let output = run_generate_err(&p);
    assert!(String::from_utf8_lossy(&output.stderr).contains("Cargo.toml"));
    assert_eq!(fs::read_to_string(p.types_out).unwrap(), "old metadata");
    assert!(!p.commands_out.exists());
}

#[test]
fn inline_alias_uses_the_selected_declaration_and_its_nested_types() {
    let p = Project::with_source(
        r#"
        mod legacy {
            pub struct Config { pub retired: String }
            pub struct Target { pub old_id: i64 }
        }
        mod current {
            pub struct Config { pub label: String, pub target: Target }
            pub struct Target { pub id: i64 }
        }
        use crate::current::Config as Active;
        #[tauri::command]
        fn read() -> Active { todo!() }
    "#,
    );
    run_generate_ok(&p);
    let types = fs::read_to_string(p.types_out).unwrap();
    assert!(types.contains("label: string;"), "{types}");
    assert!(types.contains("target: Target;"), "{types}");
    assert!(types.contains("id: number;"), "{types}");
    assert!(types.contains("export type Active = Config;"), "{types}");
    assert!(
        !types.contains("retired") && !types.contains("old_id"),
        "{types}"
    );
}

#[test]
fn two_distinct_inline_declarations_cannot_share_a_typescript_name() {
    let p = Project::with_source(
        r#"
        mod a { pub struct Config { pub n: i32 } }
        mod b { pub struct Config { pub s: String } }
        #[tauri::command] fn first() -> a::Config { todo!() }
        #[tauri::command] fn second() -> b::Config { todo!() }
    "#,
    );
    let result = run_generate_err(&p);
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(
        error.contains("a::Config") && error.contains("b::Config"),
        "{error}"
    );
    assert!(!p.commands_out.exists() && !p.types_out.exists());
}

#[test]
fn a_local_state_is_a_payload_and_an_imported_tauri_state_is_injected() {
    let p = Project::with_source(
        r#"
        use tauri::State as Injected;
        pub struct State { pub ready: bool }
        #[tauri::command]
        fn save(payload: State, app: Injected<'_, AppState>) { }
    "#,
    );
    run_generate_ok(&p);
    let commands = fs::read_to_string(p.commands_out).unwrap();
    assert!(
        commands.contains("save(payload: State): Promise<void>"),
        "{commands}"
    );
    assert!(!commands.contains("Injected"), "{commands}");
}

#[test]
fn a_parse_error_keeps_the_previous_bindings() {
    let p = Project::with_source("#[tauri::command] fn unfinished(");
    fs::write(&p.types_out, "old types").unwrap();
    fs::write(&p.commands_out, "old commands").unwrap();
    let output = run_generate_err(&p);
    assert!(String::from_utf8_lossy(&output.stderr).contains("lib.rs"));
    assert_eq!(fs::read_to_string(p.types_out).unwrap(), "old types");
    assert_eq!(fs::read_to_string(p.commands_out).unwrap(), "old commands");
}
