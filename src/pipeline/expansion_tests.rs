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

#[test]
fn include_uses_active_library_declarations_and_keeps_binary_events() {
    let dir = tempfile::tempdir().unwrap();
    let lib = dir.path().join("lib.rs");
    let bin = dir.path().join("main.rs");
    fs::write(
        &lib,
        r#"
        #[cfg(any())] #[ts(include)] struct Disabled;
        #[cfg(any())] #[tauri::command] fn disabled_event() -> Disabled { todo!() }
        #[cfg_attr(all(), ts(include))] struct Active;
        #[cfg(any())] #[ts(include)] struct Mode { inactive: bool }
        #[cfg(all())] struct Mode { active: bool }
        define_event!();
        "#,
    )
    .unwrap();
    fs::write(
        &bin,
        r#"
        #[ts(include)] enum Binary { Ready }
        #[tauri::command] fn from_binary() -> Binary { todo!() }
    "#,
    )
    .unwrap();
    let mut config = Config::default_config();
    config.input.source_dir = dir.path().to_owned();
    let expanded = r#"
        #[ts(include)] struct Active;
        struct Mode { active: bool }
        mod events { #[ts(include)] struct Generated; }
    "#;
    let (commands, resolver) = Pipeline::new(false)
        .parse_files(&[lib, bin], &config, Some(expanded))
        .unwrap();
    assert_eq!(
        commands
            .iter()
            .map(|cmd| cmd.name.as_str())
            .collect::<Vec<_>>(),
        ["from_binary"]
    );
    let models =
        collect::collect_reachable_types(&commands, &resolver, None, &Diagnostics::default());
    assert!(models.conflicts.is_empty());
    let mut names: Vec<_> = models.structs.iter().map(|s| s.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["Active", "Generated"]);
    assert_eq!(models.enums.len(), 1);
    assert_eq!(models.enums[0].name, "Binary");
}

#[test]
fn raw_command_names_match_tauri_wrapper_identifiers() {
    let (commands, _) = parse(
        r#"#[tauri::command(rename = "fetch_type", rename_all = "snake_case")]
           fn r#type(my_value: u32) {}"#,
        r#"
        fn r#type(my_value: u32) {}
        macro_rules! __cmd__type { () => {{ decode(Key { key: "my_value" }) }} }
        macro_rules! __tauri_command_name_type { () => { "fetch_type" }; }
        pub use {__cmd__type, __tauri_command_name_type};
        "#,
    );
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].name, "fetch_type");
    assert_eq!(commands[0].rename_all.as_deref(), Some("snake_case"));
}

#[test]
fn expanded_command_uses_the_active_signature_and_wire_name() {
    let (commands, resolver) = parse(
        r#"
        #[cfg(any())] #[tauri::command] fn status() -> Stale { todo!() }
        #[cfg(all())] #[tauri::command(rename = "active")] fn status() -> Current { todo!() }
        #[cfg(any())] struct Stale;
        #[ts(include)] struct Current { up: bool }
        "#,
        r#"
        #[ts(include)] struct Current { up: bool }
        fn status() -> Current { todo!() }
        macro_rules! __tauri_command_name_status { () => { "active" }; }
        pub use {__cmd__status, __tauri_command_name_status};
        "#,
    );
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].name, "active");
    assert!(commands[0].source_file.ends_with("lib.rs"));
    let models =
        collect::collect_reachable_types(&commands, &resolver, None, &Diagnostics::default());
    assert_eq!(models.structs.len(), 1);
    assert_eq!(models.structs[0].name, "Current");
    assert!(models.unresolved.is_empty());
}

#[test]
fn expanded_event_uses_the_active_imports_fields_and_variants() {
    let (commands, resolver) = parse(
        r#"
        mod old { pub enum Status { Legacy } }
        mod live { pub enum Status { Sent, #[cfg(any())] Removed } }
        #[cfg(any())] use old::Status;
        #[cfg(all())] use live::Status;
        #[ts(include)]
        struct Update {
            #[cfg_attr(all(), serde(rename = "messageId"))] id: u8,
            #[cfg(any())] disabled: String,
            status: Status,
        }
        "#,
        r#"
        mod old { pub enum Status { Legacy } }
        mod live { pub enum Status { Sent } }
        use live::Status;
        #[ts(include)]
        struct Update { #[serde(rename = "messageId")] id: u8, status: Status }
        "#,
    );
    let models =
        collect::collect_reachable_types(&commands, &resolver, None, &Diagnostics::default());
    assert!(models.conflicts.is_empty(), "{:?}", models.conflicts);
    let update = &models.structs[0];
    assert!(update.source_file.ends_with("lib.rs"));
    assert_eq!(update.fields.len(), 2);
    assert_eq!(update.fields[0].name, "messageId");
    assert_eq!(models.enums[0].variants.len(), 1);
    assert_eq!(models.enums[0].variants[0].name, "Sent");
}

#[test]
fn expansion_respects_excluded_files_and_directories() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = Config::default_config();
    config.input.source_dir = dir.path().to_owned();
    config.input.exclude = vec![
        "hidden.rs".into(),
        "other.rs".into(),
        "private".into(),
        "visible.rs".into(),
    ];
    fs::write(
        dir.path().join("lib.rs"),
        r#"mod hidden; #[cfg_attr(all(),path="other.rs")] mod custom; mod private; mod visible {}"#,
    )
    .unwrap();
    fs::create_dir(dir.path().join("private")).unwrap();
    for name in ["hidden.rs", "other.rs", "private/mod.rs", "visible.rs"] {
        fs::write(dir.path().join(name), "").unwrap();
    }
    let expanded = r#"
        mod hidden {
            #[ts(include)] pub struct Secret;
            pub fn internal() {}
            pub use __cmd__internal;
        }
        #[path = "other.rs"] mod custom { #[ts(include)] pub struct Other; }
        mod private { mod nested { #[ts(include)] pub struct Internal; } }
        mod visible { #[ts(include)] pub struct Public; }
    "#;
    let pipeline = Pipeline::new(false);
    let files = Pipeline::scanner(&config).scan().unwrap();
    let (commands, resolver) = pipeline
        .parse_files(&files, &config, Some(expanded))
        .unwrap();
    assert!(commands.is_empty());
    let models =
        collect::collect_reachable_types(&commands, &resolver, None, &Diagnostics::default());
    let names: Vec<_> = models.structs.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["Public"]);
}

#[test]
fn expanded_library_keeps_commands_and_events_in_other_cargo_targets() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = Config::default_config();
    config.input.source_dir = dir.path().to_owned();
    let lib = "mod events { #[ts(include)] pub struct Library; }";
    let manifest = dir.path().join("Cargo.toml");
    fs::write(&manifest, "[[bin]]\nname='custom'\npath='runner.rs'").unwrap();
    config.input.cargo_manifest = Some(manifest);
    fs::create_dir_all(dir.path().join("bin/tools")).unwrap();
    for (name, source) in [
        ("lib.rs", lib),
        ("main.rs", "mod events; fn main() {}"),
        ("events.rs", "#[ts(include)] pub struct AppEvent;"),
        ("runner.rs", "#[ts(include)] struct Extra;"),
        (
            "bin/admin.rs",
            "#[ts(include)] struct Ready; #[tauri::command] fn ping() {}",
        ),
        (
            "bin/tools/main.rs",
            "mod worker; pub struct Job { pub data: String }",
        ),
        (
            "bin/tools/worker.rs",
            "#[ts(include)] pub struct Worker { pub job: crate::Job }",
        ),
    ] {
        fs::write(dir.path().join(name), source).unwrap();
    }
    let files = Pipeline::scanner(&config).scan().unwrap();
    let (commands, resolver) = Pipeline::new(false)
        .parse_files(&files, &config, Some(lib))
        .unwrap();
    let models =
        collect::collect_reachable_types(&commands, &resolver, None, &Diagnostics::default());
    let mut names: Vec<_> = models.structs.iter().map(|s| s.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        ["AppEvent", "Extra", "Job", "Library", "Ready", "Worker"]
    );
    assert!(models.unresolved.is_empty());
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].name, "ping");
}

#[test]
fn library_and_binary_can_reference_one_shared_event_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = Config::default_config();
    config.input.source_dir = dir.path().to_owned();
    let event = "#[ts(include)] pub struct Shared { pub id: u32 }";
    let lib = "#[ts(include)] pub struct Library { pub event: events::Shared }";
    fs::write(dir.path().join("lib.rs"), format!("mod events; {lib}")).unwrap();
    fs::write(dir.path().join("events.rs"), event).unwrap();
    fs::write(
        dir.path().join("main.rs"),
        "mod events; #[ts(include)] struct Main { event: events::Shared }",
    )
    .unwrap();
    let files = Pipeline::scanner(&config).scan().unwrap();
    let expanded = format!("mod events {{ {event} }} {lib}");
    for code in [None, Some(expanded.as_str())] {
        let (commands, resolver) = Pipeline::new(false)
            .parse_files(&files, &config, code)
            .unwrap();
        let models =
            collect::collect_reachable_types(&commands, &resolver, None, &Diagnostics::default());
        assert!(models.unresolved.is_empty(), "{:?}", models.unresolved);
        assert!(models.conflicts.is_empty(), "{:?}", models.conflicts);
        assert_eq!(models.structs.len(), 3);
    }
}

#[test]
fn shared_command_with_the_same_argument_keys_is_not_a_duplicate() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = Config::default_config();
    config.input.source_dir = dir.path().to_owned();
    for file in ["main.rs", "lib.rs"] {
        fs::write(dir.path().join(file), "mod events;").unwrap();
    }
    fs::write(
        dir.path().join("events.rs"),
        r#"#[tauri::command(rename_all = "snake_case")] fn ping(id: u32) {}"#,
    )
    .unwrap();
    let expanded = "mod events { fn ping(id: u32) {} pub use __cmd__ping; }";
    let files = Pipeline::scanner(&config).scan().unwrap();
    let (commands, _) = Pipeline::new(false)
        .parse_files(&files, &config, Some(expanded))
        .unwrap();
    assert_eq!(commands.len(), 1);
}

#[test]
fn expansion_keeps_binary_only_and_independently_scanned_child_files() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = Config::default_config();
    config.input.source_dir = dir.path().to_owned();
    config.input.exclude = vec!["parent.rs".into()];
    fs::create_dir(dir.path().join("parent")).unwrap();
    for (name, source) in [
        ("lib.rs", "#[cfg(any())] mod events; mod parent;"),
        ("main.rs", "mod events; fn main() {}"),
        ("events.rs", "#[ts(include)] pub struct Binary;"),
        ("parent.rs", "#[ts(include)] struct Hidden; pub mod child;"),
        ("parent/child.rs", "#[ts(include)] pub struct Child;"),
    ] {
        fs::write(dir.path().join(name), source).unwrap();
    }
    let expanded = "mod parent { #[ts(include)] struct Hidden; pub mod child { #[ts(include)] pub struct Child; } }";
    let files = Pipeline::scanner(&config).scan().unwrap();
    let (commands, resolver) = Pipeline::new(false)
        .parse_files(&files, &config, Some(expanded))
        .unwrap();
    let models =
        collect::collect_reachable_types(&commands, &resolver, None, &Diagnostics::default());
    let mut names: Vec<_> = models.structs.iter().map(|s| s.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["Binary", "Child"]);
}

#[test]
fn cfg_module_alternatives_do_not_override_file_exclusions() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = Config::default_config();
    config.input.source_dir = dir.path().to_owned();
    config.input.exclude = vec!["hidden.rs".into(), "visible.rs".into()];
    fs::write(
        dir.path().join("lib.rs"),
        r#"
        #[cfg(all())] mod hidden;
        #[cfg(any())] mod hidden {}
        #[cfg(all())] mod visible { #[ts(include)] pub struct Allowed; }
        #[cfg(any())] mod visible;
    "#,
    )
    .unwrap();
    fs::write(
        dir.path().join("hidden.rs"),
        "#[ts(include)] pub struct Hidden;",
    )
    .unwrap();
    fs::write(dir.path().join("visible.rs"), "pub struct Unused;").unwrap();
    let expanded = r#"
        mod hidden { #[ts(include)] pub struct Hidden; }
        mod visible { #[ts(include)] pub struct Allowed; }
    "#;
    let lib = dir.path().join("lib.rs");
    let items = syn::parse_file(&fs::read_to_string(&lib).unwrap())
        .unwrap()
        .items;
    let sources = BTreeMap::from([(lib, items)]);
    let mut syntax = syn::parse_file(expanded).unwrap();
    let targets = modules::Targets::discover(&config.input).unwrap();
    let layout =
        modules::Modules::from_sources(&sources, dir.path(), &targets, Some(&syntax)).unwrap();
    layout
        .filter_expanded(
            &mut syntax.items,
            dir.path(),
            &Pipeline::scanner(&config),
            false,
            || Ok([dir.path().join("hidden.rs").canonicalize().unwrap()].into()),
        )
        .unwrap();
    let mut resolver = ModuleResolver::new();
    resolver.merge_expanded_scopes(&syntax.items);
    resolver.index_definitions(Path::new("<cargo-expand>"), &syntax.items);
    let models = collect::collect_reachable_types(&[], &resolver, None, &Diagnostics::default());
    let names: Vec<_> = models.structs.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["Allowed"]);
}

#[test]
fn excluding_the_library_root_keeps_binary_and_external_module_events() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = Config::default_config();
    config.input.source_dir = dir.path().to_owned();
    config.input.exclude = vec!["lib.rs".into()];
    fs::write(
        dir.path().join("lib.rs"),
        r#"
        #[ts(include)] struct Root;
        mod local { #[ts(include)] pub struct Inline; }
        mod events;
    "#,
    )
    .unwrap();
    fs::write(dir.path().join("local.rs"), "#[ts(include)] struct Other;").unwrap();
    fs::write(dir.path().join("events.rs"), "make_event!();").unwrap();
    fs::write(dir.path().join("main.rs"), "#[ts(include)] struct Binary;").unwrap();
    let expanded = r#"
        #[ts(include)] struct Root;
        fn internal() {}
        pub use __cmd__internal;
        mod local { #[ts(include)] pub struct Inline; }
        mod events { #[ts(include)] pub struct Generated; }
    "#;
    let files = Pipeline::scanner(&config).scan().unwrap();
    let (commands, resolver) = Pipeline::new(false)
        .parse_files(&files, &config, Some(expanded))
        .unwrap();
    assert!(commands.is_empty());
    let models =
        collect::collect_reachable_types(&commands, &resolver, None, &Diagnostics::default());
    let mut names: Vec<_> = models.structs.iter().map(|s| s.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["Binary", "Generated"]);
}
