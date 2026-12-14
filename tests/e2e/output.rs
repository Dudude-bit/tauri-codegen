use crate::helpers::{run_generate_err, run_generate_ok, Project};
use std::{
    fs,
    path::Path,
    time::{Duration, SystemTime},
};
use tauri_ts_generator::{config::Config, pipeline::Pipeline};

const COMMAND: &str = "#[tauri::command] fn greet() -> String { todo!() }";
const CONFIG: &str = "tauri-codegen.toml";

fn configure(p: &Project, old: &str, new: &str) {
    let config = p.root().join(CONFIG);
    let text = fs::read_to_string(&config).unwrap();
    fs::write(config, text.replace(old, new)).unwrap();
}

#[test]
fn identical_paths_do_not_overwrite_preexisting_output() {
    for path in [
        "src/generated/types.ts",
        "./src/generated/../generated/types.ts",
    ] {
        let p = Project::with_source(COMMAND);
        fs::write(&p.types_out, "saved").unwrap();
        configure(&p, "src/generated/commands.ts", path);
        let err = run_generate_err(&p);
        assert!(String::from_utf8_lossy(&err.stderr).contains("types.ts"));
        assert_eq!(fs::read_to_string(p.types_out).unwrap(), "saved");
    }
}

#[test]
fn nonexistent_destinations_must_be_distinct_even_with_parent_components() {
    let p = Project::with_source(COMMAND);
    configure(
        &p,
        "src/generated/commands.ts",
        "src/generated/sub/../types.ts",
    );
    run_generate_err(&p);
    assert!(!p.types_out.exists());
}

#[test]
fn source_directory_must_be_a_directory_for_cli_and_library() {
    let p = Project::with_source(COMMAND);
    configure(&p, "src-tauri/src", "src-tauri/src/lib.rs");
    let result = run_generate_err(&p);
    assert!(String::from_utf8_lossy(&result.stderr).contains("lib.rs"));
    let mut config = Config::default_config();
    config.input.source_dir = p.root().join("src-tauri/src/lib.rs");
    config.output.types_file = p.types_out.clone();
    config.output.commands_file = p.commands_out.clone();
    assert!(Pipeline::new(false).run(&config).is_err());
    assert!(!p.types_out.exists() && !p.commands_out.exists());
}

#[test]
fn library_rejects_same_path_for_both_outputs() {
    let p = Project::with_source(COMMAND);
    let mut config = Config::default_config();
    config.input.source_dir = p.root().join("src-tauri/src");
    config.output.types_file = p.types_out.clone();
    config.output.commands_file = p.types_out.clone();
    let error = Pipeline::new(false).run(&config).unwrap_err();
    assert!(format!("{error:#}").contains("types.ts"));
    assert!(!p.types_out.exists());
}

#[test]
fn cannot_replace_source_or_configuration() {
    for input in ["src-tauri/src/lib.rs", CONFIG, "Cargo.toml"] {
        let p = Project::with_source(COMMAND);
        fs::write(p.root().join("Cargo.toml"), "[workspace]").unwrap();
        configure(&p, "src/generated/commands.ts", input);
        let original = fs::read(p.root().join(input)).unwrap();
        run_generate_err(&p);
        assert_eq!(fs::read(p.root().join(input)).unwrap(), original);
        assert!(!p.types_out.exists());
    }
}

#[test]
fn invalid_second_destination_leaves_the_first_file_untouched() {
    let p = Project::with_source(COMMAND);
    fs::write(&p.types_out, "keep").unwrap();
    fs::create_dir(&p.commands_out).unwrap();
    let result = run_generate_err(&p);
    assert!(String::from_utf8_lossy(&result.stderr).contains("commands.ts"));
    assert_eq!(fs::read_to_string(p.types_out).unwrap(), "keep");
    assert!(p.commands_out.is_dir());
}

fn set_time(path: &Path) -> SystemTime {
    let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
    fs::metadata(path).unwrap().modified().unwrap()
}

#[test]
fn regenerate_changes_only_files_with_new_contents() {
    let p = Project::with_source(COMMAND);
    run_generate_ok(&p);
    let types_time = set_time(&p.types_out);
    let commands_time = set_time(&p.commands_out);
    run_generate_ok(&p);
    assert_eq!(
        fs::metadata(&p.types_out).unwrap().modified().unwrap(),
        types_time
    );
    assert_eq!(
        fs::metadata(&p.commands_out).unwrap().modified().unwrap(),
        commands_time
    );
    p.add_source("extra.rs", "#[tauri::command] fn fetch() {}");
    run_generate_ok(&p);
    assert_eq!(
        fs::metadata(&p.types_out).unwrap().modified().unwrap(),
        types_time
    );
    assert!(fs::read_to_string(p.commands_out)
        .unwrap()
        .contains("function fetch"));
}

#[test]
fn hard_linked_outputs_and_sources_are_protected() {
    for source in [true, false] {
        let p = Project::with_source(COMMAND);
        fs::write(&p.types_out, "saved").unwrap();
        let target = if source {
            p.root().join("src-tauri/src/lib.rs")
        } else {
            p.types_out.clone()
        };
        fs::hard_link(&target, &p.commands_out).unwrap();
        let original = fs::read(&target).unwrap();
        run_generate_err(&p);
        assert_eq!(fs::read(&target).unwrap(), original);
        assert_eq!(fs::read_to_string(p.types_out).unwrap(), "saved");
    }
}

#[cfg(unix)]
#[test]
fn a_linked_destination_cannot_redirect_writes_to_an_input() {
    let p = Project::with_source(COMMAND);
    let target = p.root().join("src-tauri/src/lib.rs");
    std::os::unix::fs::symlink(&target, &p.commands_out).unwrap();
    run_generate_err(&p);
    assert_eq!(fs::read_to_string(target).unwrap(), COMMAND);
    assert!(!p.types_out.exists());
    assert!(p.commands_out.is_symlink());
}

#[cfg(unix)]
#[test]
fn file_modes_survive_regeneration_and_read_only_files_are_preserved() {
    use std::os::unix::fs::PermissionsExt;
    let p = Project::with_source(COMMAND);
    fs::write(&p.types_out, "a").unwrap();
    fs::set_permissions(&p.types_out, fs::Permissions::from_mode(0o640)).unwrap();
    fs::write(&p.commands_out, "b").unwrap();
    fs::set_permissions(&p.commands_out, fs::Permissions::from_mode(0o444)).unwrap();
    run_generate_err(&p);
    assert_eq!(fs::read_to_string(&p.types_out).unwrap(), "a");
    assert_eq!(fs::read_to_string(&p.commands_out).unwrap(), "b");
    fs::set_permissions(&p.commands_out, fs::Permissions::from_mode(0o644)).unwrap();
    run_generate_ok(&p);
    assert_eq!(
        fs::metadata(&p.types_out).unwrap().permissions().mode() & 0o777,
        0o640
    );
}

#[test]
fn imports_use_relative_paths_for_mixed_absolute_and_relative_inputs() {
    let p = Project::with_source("struct User {} #[tauri::command] fn get() -> User { todo!() }");
    let absolute = p.root().join("src/.models/sub/./schema.ts");
    configure(
        &p,
        "src/generated/types.ts",
        &absolute.to_string_lossy().replace('\\', "/"),
    );
    run_generate_ok(&p);
    let commands = fs::read_to_string(p.commands_out).unwrap();
    assert!(
        commands.contains(r#"from "../.models/sub/schema""#),
        "{commands}"
    );
}

#[test]
fn a_custom_config_is_protected_through_initially_missing_directories() {
    let p = Project::with_source(COMMAND);
    let config = p.root().join("codegen.cfg");
    let original = fs::read_to_string(p.root().join(CONFIG))
        .unwrap()
        .replace("src/generated/types.ts", "missing/../codegen.cfg");
    fs::write(&config, &original).unwrap();
    let result = std::process::Command::new(crate::helpers::binary_path())
        .current_dir(p.root())
        .args(["generate", "--config", "codegen.cfg"])
        .output()
        .unwrap();
    assert_eq!(fs::read_to_string(config).unwrap(), original);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("codegen.cfg"));
    assert!(!p.commands_out.exists());
}

#[test]
fn loading_a_config_rejects_a_future_alias_without_creating_the_directory() {
    let p = Project::with_source(COMMAND);
    let root = p.root();
    let config = root.join("special.cfg");
    let mut settings = Config::default_config();
    settings.input.source_dir = root.join("src-tauri/src");
    settings.output.types_file = root.join("new/../special.cfg");
    settings.output.commands_file = p.commands_out.clone();
    settings.save(&config).unwrap();
    assert!(Config::load(&config).is_err());
    assert!(!root.join("new").exists());
}

#[test]
fn lockfile_guard_is_case_insensitive_on_all_filesystems() {
    let p = Project::with_source(COMMAND);
    fs::write(p.root().join("Cargo.lock"), "lockfile").unwrap();
    configure(&p, "src/generated/types.ts", "cargo.lock");
    run_generate_err(&p);
    assert_eq!(
        fs::read_to_string(p.root().join("Cargo.lock")).unwrap(),
        "lockfile"
    );
    assert!(!p.commands_out.exists());
}
