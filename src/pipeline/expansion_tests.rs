use super::*;

fn parse(source: &str, expanded: &str) -> (Vec<TauriCommand>, ModuleResolver) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");
    fs::write(&path, source).unwrap();
    let mut config = Config::default_config();
    config.input.source_dir = dir.path().to_owned();
    let (commands, resolver) = Pipeline::new(false)
        .parse_files(&[path], &config, Some(expanded))
        .unwrap();
    (commands, resolver)
}

#[test]
fn expanded_declarations_keep_module_scope_and_use_bindings() {
    let (commands, resolver) = parse(
        r#"
        mod old { pub struct User { pub obsolete: String } }
        mod api { generate!(); }
        mod other { generate!(); }
    "#,
        r#"
        mod old { pub struct User { pub obsolete: String } }
        mod api {
            pub struct User { pub id: u32 }
            pub fn get() -> User { todo!() }
            pub use __cmd__get;
        }
        mod other {
            use crate::api::User as Input;
            pub fn send(input: Input) {}
            pub use __cmd__send;
        }
    "#,
    );
    let result =
        collect::collect_reachable_types(&commands, &resolver, None, &Diagnostics::default());
    assert!(result.unresolved.is_empty(), "{:?}", result.unresolved);
    assert_eq!(result.structs.len(), 1);
    assert_eq!(result.structs[0].fields[0].name, "id");
    assert_eq!(result.aliases[0].name, "Input");
}

#[test]
fn a_macro_cannot_hide_a_duplicate_wire_command() {
    let (commands, _) = parse(
        r#"
        #[tauri::command] fn get() {}
        make_commands!();
    "#,
        r#"
        fn get() {}
        pub use __cmd__get;
        mod api {
            fn other() {}
            macro_rules! __tauri_command_name_other { () => { "get" }; }
            pub use {__cmd__other, __tauri_command_name_other};
        }
    "#,
    );
    assert_eq!(commands.len(), 2);
    assert!(Pipeline::new(false)
        .check_duplicate_command_names(&commands)
        .is_err());
}

#[test]
fn expansion_can_disambiguate_conditional_declarations() {
    let (commands, resolver) = parse(
        r#"#[cfg(windows)] struct User { id: String }
           #[cfg(unix)] struct User { name: String }
           #[tauri::command] fn get() -> User { todo!() }"#,
        r#"struct User { name: String }
           fn get() -> User { todo!() }
           pub use __cmd__get;"#,
    );
    let models =
        collect::collect_reachable_types(&commands, &resolver, None, &Diagnostics::default());
    assert!(models.conflicts.is_empty());
    assert_eq!(models.structs[0].fields[0].name, "name");
}
