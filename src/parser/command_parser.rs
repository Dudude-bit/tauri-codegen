use crate::models::{CommandArg, RustType, TauriCommand};
use crate::resolver::{ModuleResolver, TypeScope};
use anyhow::Result;
use std::path::Path;
use syn::{FnArg, ReturnType};

use super::type_extractor::parse_in_scope;

/// Parse a Rust source file and extract Tauri commands.
///
/// Looks for `#[tauri::command]` (or `#[command]`) on free fns, impl
/// methods, and items inside inline `mod` blocks at any depth.
pub fn parse_commands(content: &str, source_file: &Path) -> Result<Vec<TauriCommand>> {
    let syntax = syn::parse_file(content)?;
    let resolver = ModuleResolver::for_items(&syntax.items);
    Ok(commands_in_scope(
        &syntax.items,
        source_file,
        &resolver,
        false,
    ))
}

/// Parse commands from `cargo expand` output. Tauri replaces the attribute
/// with a sibling `use __cmd__name` item. Original `rename_all` metadata is
/// unavailable on commands generated entirely by macros.
pub fn parse_expanded_commands(content: &str, source_file: &Path) -> Result<Vec<TauriCommand>> {
    let syntax = syn::parse_file(content)?;
    let resolver = ModuleResolver::for_items(&syntax.items);
    Ok(commands_in_scope(
        &syntax.items,
        source_file,
        &resolver,
        true,
    ))
}

// Import resolution needs the full module index, but no function bodies.
pub(crate) fn retain_bindings(items: &mut Vec<syn::Item>) {
    items.retain_mut(|item| match item {
        syn::Item::Struct(_) | syn::Item::Enum(_) | syn::Item::Type(_) => true,
        syn::Item::Fn(f) if f.attrs.iter().any(is_tauri_command_attr) => {
            f.block.stmts = Vec::new();
            true
        }
        syn::Item::Impl(block) => {
            block.items.retain_mut(|item| match item {
                syn::ImplItem::Fn(f) if f.attrs.iter().any(is_tauri_command_attr) => {
                    f.block.stmts = Vec::new();
                    true
                }
                _ => false,
            });
            !block.items.is_empty()
        }
        syn::Item::Mod(m) => m.content.as_mut().is_some_and(|(_, inner)| {
            retain_bindings(inner);
            !inner.is_empty()
        }),
        _ => false,
    });
    items.shrink_to_fit();
}

pub(crate) fn commands_in_scope(
    items: &[syn::Item],
    source_file: &Path,
    resolver: &ModuleResolver,
    expanded: bool,
) -> Vec<TauriCommand> {
    let mut commands = Vec::new();
    walk_for_commands(
        items,
        expanded,
        source_file,
        &resolver.type_scope(source_file),
        &mut commands,
    );
    commands
}

fn walk_for_commands(
    items: &[syn::Item],
    expanded: bool,
    source_file: &Path,
    scope: &TypeScope<'_>,
    out: &mut Vec<TauriCommand>,
) {
    let mut markers = std::collections::HashSet::new();
    if expanded {
        for item in items {
            if let syn::Item::Use(u) = item {
                walk_use_tree(&u.tree, &mut markers);
            }
        }
    }
    let command = |sig: &syn::Signature, attrs: &[syn::Attribute]| {
        let selected = if expanded {
            markers.contains(&sig.ident.to_string())
        } else {
            attrs.iter().any(is_tauri_command_attr)
        };
        selected.then(|| parse_command_from_signature(sig, attrs, source_file, scope))
    };
    for item in items {
        match item {
            syn::Item::Fn(f) => out.extend(command(&f.sig, &f.attrs)),
            syn::Item::Impl(block) => {
                for method in &block.items {
                    if let syn::ImplItem::Fn(f) = method {
                        out.extend(command(&f.sig, &f.attrs));
                    }
                }
            }
            syn::Item::Mod(m) => {
                if let Some((_, inner)) = &m.content {
                    walk_for_commands(inner, expanded, source_file, &scope.child(&m.ident), out);
                }
            }
            _ => {}
        }
    }
}

fn walk_use_tree(tree: &syn::UseTree, names: &mut std::collections::HashSet<String>) {
    match tree {
        syn::UseTree::Path(path) => walk_use_tree(&path.tree, names),
        syn::UseTree::Group(group) => {
            for inner in &group.items {
                walk_use_tree(inner, names);
            }
        }
        syn::UseTree::Name(name) => {
            let ident = name.ident.to_string();
            if let Some(stripped) = ident.strip_prefix("__cmd__") {
                names.insert(stripped.to_string());
            }
        }
        syn::UseTree::Rename(rename) => {
            let ident = rename.ident.to_string();
            if let Some(stripped) = ident.strip_prefix("__cmd__") {
                names.insert(stripped.to_string());
            }
        }
        syn::UseTree::Glob(_) => {}
    }
}

/// Check if an attribute is #[tauri::command] or #[command] (with or without arguments)
fn is_tauri_command_attr(attr: &syn::Attribute) -> bool {
    let path = match &attr.meta {
        syn::Meta::Path(path) => path,
        syn::Meta::List(list) => &list.path,
        _ => return false,
    };

    let segments: Vec<_> = path.segments.iter().map(|s| s.ident.to_string()).collect();
    // Check for #[tauri::command] or #[command]
    (segments.len() == 2 && segments[0] == "tauri" && segments[1] == "command")
        || (segments.len() == 1 && segments[0] == "command")
}

/// Extract rename_all value from #[tauri::command(rename_all = "...")]
fn extract_rename_all(attrs: &[syn::Attribute]) -> Option<String> {
    for attr in attrs {
        if !is_tauri_command_attr(attr) {
            continue;
        }

        if let syn::Meta::List(list) = &attr.meta {
            // Parse the tokens inside the parentheses
            let tokens = list.tokens.clone();
            if let Ok(nested) = syn::parse2::<syn::ExprAssign>(tokens.clone()) {
                // Check for rename_all = "value"
                if let syn::Expr::Path(path) = nested.left.as_ref() {
                    if path.path.is_ident("rename_all") {
                        if let syn::Expr::Lit(lit) = nested.right.as_ref() {
                            if let syn::Lit::Str(lit_str) = &lit.lit {
                                return Some(lit_str.value());
                            }
                        }
                    }
                }
            }
        }
    }
    None
}

/// Parse a function signature into a TauriCommand
fn parse_command_from_signature(
    sig: &syn::Signature,
    attrs: &[syn::Attribute],
    source_file: &Path,
    scope: &TypeScope<'_>,
) -> TauriCommand {
    let name = sig.ident.to_string();
    let args = sig
        .inputs
        .iter()
        .filter_map(|arg| parse_fn_arg(arg, scope))
        .collect();
    let return_type = parse_return_type(&sig.output, scope);
    let rename_all = extract_rename_all(attrs);

    TauriCommand {
        name,
        args,
        return_type,
        source_file: source_file.to_path_buf(),
        rename_all,
    }
}

/// Parse a function argument
fn parse_fn_arg(arg: &FnArg, scope: &TypeScope<'_>) -> Option<CommandArg> {
    match arg {
        FnArg::Typed(pat_type) => {
            // Extract argument name from pattern
            let name = match pat_type.pat.as_ref() {
                syn::Pat::Ident(ident) => ident.ident.to_string(),
                _ => return None,
            };

            let ty = parse_in_scope(&pat_type.ty, &Default::default(), scope);

            Some(CommandArg { name, ty })
        }
        FnArg::Receiver(_) => None, // Skip self arguments
    }
}

/// Parse the return type of a function
fn parse_return_type(return_type: &ReturnType, scope: &TypeScope<'_>) -> Option<RustType> {
    match return_type {
        ReturnType::Default => None,
        ReturnType::Type(_, ty) => {
            let rust_type = parse_in_scope(ty, &Default::default(), scope);
            match rust_type {
                RustType::Unit => None,
                _ => Some(rust_type),
            }
        }
    }
}

#[cfg(test)]
mod tests {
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
}
