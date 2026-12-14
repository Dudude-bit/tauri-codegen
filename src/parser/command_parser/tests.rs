use super::*;
use std::path::PathBuf;

fn test_path() -> PathBuf {
    PathBuf::from("test.rs")
}

#[test]
fn test_parse_simple_command() {
    let code = r#"
            #[tauri::command]
            fn greet() {
                println!("Hello!");
            }
        "#;

    let commands = parse_commands(code, &test_path()).unwrap();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].name, "greet");
    assert!(commands[0].args.is_empty());
    assert!(commands[0].return_type.is_none());
}

#[test]
fn test_parse_command_with_short_attribute() {
    let code = r#"
            #[command]
            fn greet() {}
        "#;

    let commands = parse_commands(code, &test_path()).unwrap();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].name, "greet");
}

#[test]
fn test_parse_command_with_args() {
    let code = r#"
            #[tauri::command]
            fn get_user(id: i32, name: String) -> User {
                unimplemented!()
            }
        "#;

    let commands = parse_commands(code, &test_path()).unwrap();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].name, "get_user");
    assert_eq!(commands[0].args.len(), 2);
    assert_eq!(commands[0].args[0].name, "id");
    assert_eq!(commands[0].args[1].name, "name");
}

#[test]
fn test_parse_command_with_return_type() {
    let code = r#"
            #[tauri::command]
            fn get_user(id: i32) -> Result<User, String> {
                unimplemented!()
            }
        "#;

    let commands = parse_commands(code, &test_path()).unwrap();
    assert_eq!(commands.len(), 1);
    assert!(commands[0].return_type.is_some());

    match &commands[0].return_type {
        Some(RustType::Result(inner)) => match inner.as_ref() {
            RustType::Custom { name, .. } => assert_eq!(name, "User"),
            other => panic!("Expected Custom, got {:?}", other),
        },
        other => panic!("Expected Result, got {:?}", other),
    }
}

#[test]
fn test_parse_async_command() {
    let code = r#"
            #[tauri::command]
            async fn fetch_data() -> Result<Vec<Item>, String> {
                unimplemented!()
            }
        "#;

    let commands = parse_commands(code, &test_path()).unwrap();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].name, "fetch_data");
    assert!(commands[0].return_type.is_some());
}

#[test]
fn test_parse_command_in_mod() {
    let code = r#"
            mod commands {
                #[tauri::command]
                fn inner_command(id: i32) -> String {
                    unimplemented!()
                }
            }
        "#;

    let commands = parse_commands(code, &test_path()).unwrap();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].name, "inner_command");
}

#[test]
fn test_parse_multiple_commands() {
    let code = r#"
            #[tauri::command]
            fn command_one() {}

            #[tauri::command]
            fn command_two(id: i32) -> String {
                unimplemented!()
            }

            #[tauri::command]
            async fn command_three() -> Result<(), String> {
                Ok(())
            }
        "#;

    let commands = parse_commands(code, &test_path()).unwrap();
    assert_eq!(commands.len(), 3);
    assert_eq!(commands[0].name, "command_one");
    assert_eq!(commands[1].name, "command_two");
    assert_eq!(commands[2].name, "command_three");
}

#[test]
fn test_ignore_non_command_functions() {
    let code = r#"
            fn helper_function() {}

            pub fn another_helper(x: i32) -> i32 {
                x * 2
            }

            #[tauri::command]
            fn actual_command() {}
        "#;

    let commands = parse_commands(code, &test_path()).unwrap();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].name, "actual_command");
}

#[test]
fn test_command_with_complex_types() {
    let code = r#"
            #[tauri::command]
            fn complex(
                items: Vec<Item>,
                optional: Option<String>,
                map: HashMap<String, i32>
            ) -> Result<Vec<Response>, String> {
                unimplemented!()
            }
        "#;

    let commands = parse_commands(code, &test_path()).unwrap();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].args.len(), 3);

    // Check items arg
    match &commands[0].args[0].ty {
        RustType::Vec(_) => {}
        other => panic!("Expected Vec, got {:?}", other),
    }

    // Check optional arg
    match &commands[0].args[1].ty {
        RustType::Option(_) => {}
        other => panic!("Expected Option, got {:?}", other),
    }

    // Check map arg
    match &commands[0].args[2].ty {
        RustType::HashMap { .. } => {}
        other => panic!("Expected HashMap, got {:?}", other),
    }
}

#[test]
fn test_void_return_is_none() {
    let code = r#"
            #[tauri::command]
            fn void_command() {
            }
        "#;

    let commands = parse_commands(code, &test_path()).unwrap();
    assert_eq!(commands.len(), 1);
    assert!(commands[0].return_type.is_none());
}

#[test]
fn test_unit_return_is_none() {
    let code = r#"
            #[tauri::command]
            fn unit_command() -> () {
            }
        "#;

    let commands = parse_commands(code, &test_path()).unwrap();
    assert_eq!(commands.len(), 1);
    assert!(commands[0].return_type.is_none());
}

#[test]
fn test_source_file_is_set() {
    let code = r#"
            #[tauri::command]
            fn my_command() {}
        "#;

    let path = PathBuf::from("src/commands.rs");
    let commands = parse_commands(code, &path).unwrap();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].source_file, path);
}

#[test]
fn test_parse_rename_all_snake_case() {
    let code = r#"
            #[tauri::command(rename_all = "snake_case")]
            fn my_command(user_id: i32) {}
        "#;

    let commands = parse_commands(code, &test_path()).unwrap();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].rename_all, Some("snake_case".to_string()));
}

#[test]
fn test_parse_rename_all_camel_case() {
    let code = r#"
            #[tauri::command(rename_all = "camelCase")]
            fn my_command(user_id: i32) {}
        "#;

    let commands = parse_commands(code, &test_path()).unwrap();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].rename_all, Some("camelCase".to_string()));
}

#[test]
fn test_parse_no_rename_all() {
    let code = r#"
            #[tauri::command]
            fn my_command(user_id: i32) {}
        "#;

    let commands = parse_commands(code, &test_path()).unwrap();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].rename_all, None);
}

#[test]
fn test_parse_command_short_form_with_rename_all() {
    let code = r#"
            #[command(rename_all = "snake_case")]
            fn my_command(user_id: i32) {}
        "#;

    let commands = parse_commands(code, &test_path()).unwrap();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].rename_all, Some("snake_case".to_string()));
}

// ---- Recursion / depth coverage for `parse_commands` -----------------
//
// Pre-2.0.3 the walker descended only one level into `Item::Mod` and
// looked at `Item::Fn` only inside it — `Item::Impl` blocks and any
// deeper mod nesting were silently dropped. These tests pin the
// post-refactor contract: discovery is recursive in both directions.

#[test]
fn parse_commands_finds_command_in_nested_mod() {
    let code = r#"
            mod outer {
                mod inner {
                    #[tauri::command]
                    fn deep_command(id: i32) -> String {
                        unimplemented!()
                    }
                }
            }
        "#;

    let commands = parse_commands(code, &test_path()).unwrap();
    assert_eq!(commands.len(), 1, "nested-mod command must be found");
    assert_eq!(commands[0].name, "deep_command");
}

#[test]
fn parse_commands_finds_command_in_impl_inside_mod() {
    let code = r#"
            mod commands {
                impl Service {
                    #[tauri::command]
                    fn from_impl(id: i32) -> i32 { id }
                }
            }
        "#;

    let commands = parse_commands(code, &test_path()).unwrap();
    assert_eq!(commands.len(), 1, "impl-inside-mod command must be found");
    assert_eq!(commands[0].name, "from_impl");
}

#[test]
fn parse_commands_finds_command_in_nested_impl_inside_mod() {
    // Combination case — both wrappings at once.
    let code = r#"
            mod outer {
                mod inner {
                    impl Service {
                        #[tauri::command]
                        fn deeply_buried(x: bool) -> bool { x }
                    }
                }
            }
        "#;

    let commands = parse_commands(code, &test_path()).unwrap();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].name, "deeply_buried");
}

// ---- `parse_expanded_commands` --------------------------------------
//
// Post-cargo-expand the `#[tauri::command]` attribute is gone. The
// only surviving marker is the proc-macro's `pub use __cmd__name;`
// re-export. These tests pin that the expanded-path parser keys off
// the marker and not the attribute, and that the walker shares the
// same recursion contract as `parse_commands`.

#[test]
fn parse_expanded_commands_picks_up_bare_fn_with_cmd_marker() {
    let code = r#"
            pub async fn subscribe_pod_watch(namespace: String) -> Result<String, String> {
                Ok(namespace)
            }
            #[allow(unused_imports)]
            pub use __cmd__subscribe_pod_watch;
        "#;

    let commands = parse_expanded_commands(code, &test_path()).unwrap();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].name, "subscribe_pod_watch");
    assert_eq!(commands[0].args.len(), 1);
    assert_eq!(commands[0].args[0].name, "namespace");
}

#[test]
fn parse_expanded_commands_handles_grouped_reexport() {
    // Real cargo-expand output groups multiple re-exports:
    //   pub use {__cmd__foo, __tauri_command_name_foo};
    let code = r#"
            pub async fn camel_case_cmd(my_arg: i32) -> i32 { my_arg }
            #[allow(unused_imports)]
            pub use {__cmd__camel_case_cmd, __tauri_command_name_camel_case_cmd};
        "#;

    let commands = parse_expanded_commands(code, &test_path()).unwrap();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].name, "camel_case_cmd");
}

#[test]
fn parse_expanded_commands_ignores_unrelated_uses() {
    // Plain `pub use` statements without the `__cmd__` prefix must
    // not be mistaken for commands. The function below has a
    // `pub use other_name;` sibling but no `__cmd__` marker — it is
    // not a Tauri command.
    let code = r#"
            pub fn not_a_command(x: i32) -> i32 { x }
            pub use other_name;
        "#;

    let commands = parse_expanded_commands(code, &test_path()).unwrap();
    assert!(commands.is_empty(), "got {:?}", commands);
}

#[test]
fn parse_expanded_commands_descends_into_nested_mods() {
    // Marker can be at any depth; the walker must find the fn at
    // the same depth as the marker.
    let code = r#"
            mod commands {
                mod watch {
                    pub fn subscribe_node_watch() -> Result<String, String> {
                        unimplemented!()
                    }
                    #[allow(unused_imports)]
                    pub use __cmd__subscribe_node_watch;
                }
            }
        "#;

    let commands = parse_expanded_commands(code, &test_path()).unwrap();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].name, "subscribe_node_watch");
}

#[test]
fn parse_expanded_commands_finds_method_in_impl() {
    let code = r#"
            impl Service {
                pub fn list_pods(namespace: String) -> Result<String, String> {
                    Ok(namespace)
                }
            }
            #[allow(unused_imports)]
            pub use __cmd__list_pods;
        "#;

    let commands = parse_expanded_commands(code, &test_path()).unwrap();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].name, "list_pods");
}

#[test]
fn expanded_command_reads_tauri_name_macro_only_in_its_own_module() {
    let commands = parse_expanded_commands(
        r#"
        mod api {
            pub fn get() {}
            macro_rules! __tauri_command_name_get { () => { "get-user" }; }
            pub use {__cmd__get, __tauri_command_name_get};
        }
        mod other {
            pub fn get() {}
            pub use __cmd__get;
        }
    "#,
        Path::new("lib.rs"),
    )
    .unwrap();
    assert_eq!(commands.len(), 2);
    assert_eq!(commands[0].name, "get-user");
    assert_eq!(commands[1].name, "get");
}

#[test]
fn command_patterns_and_async_flag_preserve_tauri_keys() {
    let commands = parse_commands(
        r#"
        #[tauri_macros::command(async, rename = "get", rename_all = "snake_case")]
        fn get_user(UserId(id): UserId, User { name }: User, r#class: u8) {}
    "#,
        Path::new("lib.rs"),
    )
    .unwrap();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].name, "get");
    assert_eq!(commands[0].rename_all.as_deref(), Some("snake_case"));
    let keys: Vec<_> = commands[0]
        .args
        .iter()
        .map(|arg| arg.name.as_str())
        .collect();
    assert_eq!(keys, ["UserId", "User", "class"]);
}

#[test]
fn expanded_wrapper_retains_the_tauri_argument_convention() {
    let commands = parse_expanded_commands(
        r#"
        pub fn schedule(task_id: String) {}
        macro_rules! __cmd__schedule {
            ($path:path, $invoke:ident) => {{
                $path(::tauri::ipc::CommandArg::from_command(::tauri::ipc::CommandItem {
                    name: stringify!("schedule-event"), key: "task_id", message: &message,
                }))
            }};
        }
        macro_rules! __tauri_command_name_schedule { () => { "schedule-event" }; }
        pub use {__cmd__schedule, __tauri_command_name_schedule};
    "#,
        Path::new("lib.rs"),
    )
    .unwrap();
    assert_eq!(commands[0].rename_all.as_deref(), Some("snake_case"));
    assert_eq!(commands[0].name, "schedule-event");
}
