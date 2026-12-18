# Changelog

All notable changes to `tauri-ts-generator` are listed here. Format
loosely follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/);
versioning follows [SemVer](https://semver.org/).

## 2.3.0 — 2026-12-18

### Added

- Mark a struct or enum with `#[ts(include)]` to export it and its dependencies
  to TypeScript even if no command uses it. This works for event-only projects
  and shares models with command bindings
  ([#5](https://github.com/Dudude-bit/tauri-codegen/issues/5), thanks @pipe01).
  The existing `TS` derive in `tauri-ts-generator-derive` 0.1.1 supports the marker.

### Fixed

- With `use_cargo_expand`, generate commands and models from the active library
  configuration. Respect file exclusions, conditional imports, fields and
  variants. Keep commands and models from binary targets.
- Follow Rust module names through `#[path]`, including nested files and
  shared event definitions. Preserve renamed commands with raw identifiers.
- Keep unresolved external types distinct from exported enums and unit structs
  with the same name.

## 2.2.0 — 2026-12-15

### Added

- Generate string bindings for Jiff 1.x timestamps, zoned datetimes and
  civil types ([#6](https://github.com/Dudude-bit/tauri-codegen/pull/6),
  thanks @maxpolun). The standard numeric timestamp adapters also work.
- Support Tauri command renames, aliased attributes, generic defaults,
  recursive `Self`, fixed-array elements and channel payloads behind aliases.
- Respect Serde struct tags, `rename_all_fields`, variant-level renaming,
  skipped variants and untagged fallback variants.

### Changed

- Parse each source file once and resolve reachable declarations in their
  defining modules. Distinct explicit imports can disambiguate same-named models.
- Stage generated files before replacing them and leave unchanged files alone.
  Syntax errors, failed requested macro expansion, ambiguous bindings, duplicate
  TypeScript names and unsafe destinations now stop generation.
- Represent unresolved types as `unknown` and report their origins. Previously
  these references could produce undefined TypeScript names.
- The companion `tauri-ts-generator-derive` 0.1.1 keeps the same `TS` macro
  and no longer has any dependencies.

### Fixed

- Match Serde's treatment of acronyms, raw identifiers, quoted keys, nested
  results, unit values, sparse enum maps and nullable defaulted properties.
  `std::time::Duration` generates an object with `secs` and `nanos`.
- Preserve module identity, invoke names and argument casing in unformatted
  Tauri macro expansion. Generated clients handle reserved identifiers,
  nested channels and imports across directories.

Regenerate both files together when upgrading. Check any code that relied on
the previous spelling of acronym variants, numeric standard durations or
an optional field never being `null`.

## 2.1.0 — 2026-06-11

### Added

- Support for `tauri::ipc::Channel<T>` command arguments (#4, thanks
  @lukas-runge). Channel args stay in the generated TypeScript signature
  (unlike injected types such as `State`), are typed as `Channel<T>` with
  the import from `@tauri-apps/api/core` added only when used, and each
  gets an exported `<Command><Arg>ChannelType` payload alias in the types
  file.

## 2.0.3 — 2026-05-10

### Fixed

- Macro-generated `#[tauri::command]` functions (e.g. items emitted by
  a `macro_rules!` that stamps out N typed commands) are now picked up
  from `cargo expand` output. Previously the parser keyed off the
  `#[tauri::command]` attribute, which is consumed by procedural-macro
  expansion — leaving the bare `fn` body and a sibling
  `pub use __cmd__name;` re-export that the old parser ignored. A new
  pass collects every `__cmd__X` name from `use` items and matches
  them back to function definitions.
- `parse_commands` previously recursed only one level into `Item::Mod`
  and ignored `Item::Impl` blocks inside modules entirely — commands
  in patterns like `mod a { mod b { #[tauri::command] fn x() {} } }`
  or `mod a { impl Foo { #[tauri::command] fn bar() {} } }` were
  silently dropped. The walker now fully recurses; eight new tests pin
  the contract.
- Windows CI: four `config::tests` tests panicked with
  `too few unicode value digits, expected unicode hexadecimal value`
  because the test config snippets interpolated `tempdir().path()` —
  which on Windows is a backslash path — into a TOML basic string
  (`"{}"`). Backslashes are escape characters in basic strings; `\U`
  triggers Unicode escape processing. Switching to TOML literal
  strings (`'{}'`) takes the path verbatim and fixes Windows runs.

### Changed

- Added public `parse_expanded_commands(content, source_file)` to the
  `parser` module. It complements the existing `parse_commands` and is
  what the pipeline uses internally when `use_cargo_expand = true`.
  Removed two single-use private wrappers (`parse_command_fn` and
  `parse_command_method`) whose `Option<TauriCommand>` return type
  could never be `None`; callers now use `parse_command_from_signature`
  directly via a shared `walk_for_commands` helper.

### Known limitations

- For commands generated by a `macro_rules!` that pass `rename_all`
  through `#[tauri::command(rename_all = "...")]`, the value is
  **unrecoverable** from `cargo expand` output: Tauri 2.x emits only
  `pub use {__cmd__X, __tauri_command_name_X}` on the lib side; the
  body that bakes the renaming in is generated *on the consumer side*
  by `generate_handler!` (a different crate), and is not part of the
  expanded output the generator parses. Write the command directly in
  source if `rename_all` is required.

## 2.0.1 / 2.0.2 — 2026-05-10

Initial (incomplete) attempts at the macro-generated-commands fix. The
v2.0.1 patch re-ran `parse_commands` on cargo-expand output, but
procedural-macro expansion had already stripped the
`#[tauri::command]` attribute it filtered on, so nothing was found.
The v2.0.2 patch added the `__cmd__` marker recognition but kept two
parallel walkers. Both releases are superseded by v2.0.3 — upgrade
directly.

## 2.0.0

First release on the public repository (`Dudude-bit/tauri-codegen`).
See git history for prior changes from the `tauri-ts-generator-derive`
era.
