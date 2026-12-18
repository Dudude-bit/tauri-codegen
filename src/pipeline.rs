//! Pipeline module - orchestrates the code generation process
//!
//! Flow: Scan -> Parse -> Resolve -> Collect -> Generate

pub mod collect;
mod modules;

use anyhow::{Context, Result};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use crate::cargo_expand::run_cargo_expand;
use crate::config::Config;
use crate::diagnostics::Diagnostics;
use crate::generator::{
    commands_gen::{collect_channel_type_aliases, generate_commands_file, same_invocation},
    types_gen::generate_types_file,
    GeneratorContext,
};
use crate::known_types;
use crate::models::{RustType, TauriCommand};
use crate::parser::command_parser::{commands_in_scope, retain_bindings};
use crate::resolver::ModuleResolver;
use crate::scanner::Scanner;

pub use collect::TypeCollectionResult;

/// Main pipeline for code generation
pub struct Pipeline {
    diag: Diagnostics,
}

impl Pipeline {
    pub fn new(verbose: bool) -> Self {
        Self {
            diag: Diagnostics::new(verbose),
        }
    }

    /// Generate bindings and protect the configuration file alongside the Rust inputs.
    pub fn run_from_file(&self, path: &Path) -> Result<()> {
        let config = Config::load(path)?;
        if self.diag.verbose() {
            self.diag
                .info(format!("Loaded configuration from: {}", path.display()));
        }
        self.generate(&config, Some(path))
    }

    /// Run the full generation pipeline with an in-memory configuration.
    pub fn run(&self, config: &Config) -> Result<()> {
        config.validate()?;
        self.generate(config, None)
    }

    fn generate(&self, config: &Config, source_config: Option<&Path>) -> Result<()> {
        let _diagnostics = crate::diagnostics::enter(self.diag);

        self.diag.debug(format!(
            "Scanning directory: {}",
            config.input.source_dir.display()
        ));

        // Step 1: Scan for Rust files
        let rust_files = Self::scanner(config).scan()?;

        self.diag
            .debug(format!("Found {} Rust files", rust_files.len()));

        // Step 1.5: Optionally run cargo expand for macro-generated types
        let expanded_code = if config.input.use_cargo_expand {
            let manifest = config
                .input
                .manifest()
                .context("Cannot run cargo expand without Cargo.toml. Set input.cargo_manifest.")?;
            self.diag
                .info(format!("Running cargo expand on {}", manifest.display()));
            Some(run_cargo_expand(&manifest)?.code)
        } else {
            None
        };

        // Step 2: Parse all files and build resolver
        let (mut commands, resolver) =
            self.parse_files(&rust_files, config, expanded_code.as_deref())?;

        // Step 2.5: Filter out Tauri special types (State, Window, etc.) including aliases
        self.filter_tauri_special_args(&mut commands, &resolver);

        // Step 2.6: Detect two `#[tauri::command]` functions with the same
        // name. JavaScript callers do `invoke("name", …)` — if two commands
        // share a name the generated TS would define the function twice and
        // the Rust backend only ever routes to one of them. Fail loudly.
        self.check_duplicate_command_names(&commands)?;

        // Step 3: Resolve command types and explicit exports.
        let collect::Collected {
            models: type_collection,
            info,
        } = collect::collect_models(&commands, &resolver, None, &self.diag);

        // Step 4: Check for conflicts
        if !type_collection.conflicts.is_empty() {
            self.diag.error("Type name conflicts detected:");
            for (type_name, files) in type_collection.conflicts.iter().collect::<BTreeMap<_, _>>() {
                self.diag.error(format!(
                    "  Type '{}' is used from multiple sources:",
                    type_name
                ));
                for file in files {
                    self.diag.error(format!("    - {}", file.display()));
                }
            }
            anyhow::bail!(
                "Found {} type name conflict(s). Please rename types or use explicit imports to avoid ambiguity.",
                type_collection.conflicts.len()
            );
        }

        // Step 4.5: Warn about unresolved types (likely macro-generated)
        if !type_collection.unresolved.is_empty() {
            self.diag.warn(format!(
                "{} type(s) could not be resolved and will not be generated:",
                type_collection.unresolved.len()
            ));
            for (type_name, used_in) in type_collection
                .unresolved
                .iter()
                .collect::<BTreeMap<_, _>>()
            {
                self.diag.warn(format!(
                    "  - '{}' (used in {})",
                    type_name,
                    used_in.display()
                ));
            }
            if !config.input.use_cargo_expand {
                self.diag.info("");
                self.diag.info(
                    "Hint: These types may be generated by macros (e.g., progenitor, serde, etc.).",
                );
                self.diag
                    .info("      To include macro-generated types, add to your config:");
                self.diag.info("        [input]");
                self.diag.info("        use_cargo_expand = true");
                self.diag.info("");
            }
        }

        // Summary
        self.diag.info(format!(
            "Parsed {} commands, {} structs (used), {} enums (used), {} aliases (used)",
            commands.len(),
            type_collection.structs.len(),
            type_collection.enums.len(),
            type_collection.aliases.len()
        ));

        // Step 6: Generate TypeScript files
        let mut inputs = rust_files;
        inputs.extend(source_config.map(Path::to_owned));
        self.generate_output(config, &commands, &type_collection, &inputs, info)?;

        self.diag.info("Done!");

        Ok(())
    }

    /// Step 1: Scan for Rust files
    fn scanner(config: &Config) -> Scanner {
        Scanner::new(
            config.input.source_dir.clone(),
            config.input.exclude.clone(),
        )
    }

    /// Step 2: Parse all files and build module resolver
    fn parse_files(
        &self,
        rust_files: &[PathBuf],
        config: &Config,
        expanded_code: Option<&str>,
    ) -> Result<(Vec<TauriCommand>, ModuleResolver)> {
        let mut resolver = ModuleResolver::new();
        let mut sources = BTreeMap::new();
        let scanner = Self::scanner(config);
        let targets = modules::Targets::discover(&config.input)?;
        let lib = &targets.library;
        let skip_lib = expanded_code.is_some()
            && lib.is_file()
            && lib
                .strip_prefix(&config.input.source_dir)
                .is_ok_and(|p| scanner.is_excluded(p));
        let mut files: Vec<_> = rust_files.iter().collect();
        if skip_lib {
            // Expansion still includes the root. Only its module declarations
            // tell us which items belong to independently scanned files.
            files.push(lib);
        }
        for path in files {
            let source = fs::read_to_string(path)
                .with_context(|| format!("Failed to read file: {}", path.display()))?;
            let mut syntax = syn::parse_file(&source)
                .with_context(|| format!("Failed to parse Rust source: {}", path.display()))?;
            if skip_lib && path == lib {
                syntax.items.retain(|i| matches!(i, syn::Item::Mod(_)));
            }
            retain_bindings(&mut syntax.items);
            sources.insert(path.clone(), syntax.items);
        }
        let mut expanded = expanded_code
            .map(syn::parse_file)
            .transpose()
            .context("Failed to parse cargo expand output")?;
        let layout = modules::Modules::from_sources(
            &sources,
            &config.input.source_dir,
            &targets,
            expanded.as_ref(),
        )?;
        if sources.contains_key(lib) || expanded.is_some() {
            resolver.library_name = targets.library_name;
        }
        for (path, items) in &sources {
            let base = if expanded_code.is_some() && sources.len() == 1 {
                path.as_path()
            } else {
                &config.input.source_dir
            };
            let names = layout
                .names
                .get(path)
                .map(Vec::as_slice)
                .unwrap_or_default();
            resolver.index_file(path, items, base, names.first().map(String::as_str));
            for module in names.iter().skip(1) {
                resolver.index_shared_module(path, items, module);
            }
        }
        if skip_lib {
            sources.remove(lib);
        }

        if let Some(syntax) = &mut expanded {
            if !config.input.exclude.is_empty() {
                layout.filter_expanded(
                    &mut syntax.items,
                    &config.input.source_dir,
                    &scanner,
                    skip_lib,
                    || {
                        let manifest = config
                            .input
                            .manifest()
                            .context("Cannot disambiguate modules without Cargo.toml")?;
                        crate::cargo_expand::active_files(&manifest)
                    },
                )?;
            }
            resolver.merge_expanded_scopes(&syntax.items);
        }
        let mut commands = Vec::new();
        let mut secondary = Vec::new();
        let mut command_sources = HashMap::new();
        for (path, items) in &sources {
            let primary = resolver.type_scope(path).module;
            let modules = layout
                .names
                .get(path)
                .map(Vec::as_slice)
                .unwrap_or(std::slice::from_ref(&primary));
            for module in modules {
                let scope = resolver.module_scope(module);
                let raw = commands_in_scope(items, path, &scope, false);
                if expanded.is_some() && !scope.is_binary() {
                    // Only the library expansion knows which cfg branches are active.
                    command_sources.extend(raw.into_iter().map(|(key, _)| (key, path)));
                } else {
                    resolver.index_definitions_in(path, items, module);
                    if module == &primary {
                        commands.extend(raw);
                    } else {
                        secondary.extend(
                            raw.into_iter()
                                .map(|(key, cmd)| (key.replacen(module, &primary, 1), cmd)),
                        );
                    }
                }
            }
        }
        if let Some(syntax) = expanded {
            let path = std::path::Path::new("<cargo-expand>");
            resolver.index_definitions(path, &syntax.items);
            for (key, mut command) in
                commands_in_scope(&syntax.items, path, &resolver.root_scope(), true)
            {
                if let Some(source) = command_sources.get(&key) {
                    command.source_file.clone_from(source);
                }
                commands.push((key, command));
            }
        }
        resolver.resolve_shared_types();
        for (key, mut cmd) in secondary {
            for ty in cmd
                .args
                .iter_mut()
                .map(|a| &mut a.ty)
                .chain(&mut cmd.return_type)
            {
                ty.rewrite(&mut |ty| {
                    if let RustType::Custom { name, .. } = ty {
                        if let Some(primary) = resolver.shared_keys.get(name) {
                            name.clone_from(primary);
                        }
                    }
                });
            }
            if !commands
                .iter()
                .any(|(k, c)| k == &key && same_invocation(c, &cmd))
            {
                commands.push((key, cmd));
            }
        }
        Ok((commands.into_iter().map(|(_, cmd)| cmd).collect(), resolver))
    }

    /// Step 6: Generate TypeScript output files
    fn generate_output(
        &self,
        config: &Config,
        commands: &[TauriCommand],
        models: &TypeCollectionResult,
        sources: &[PathBuf],
        info: HashMap<String, crate::parser::type_parser::ModelInfo>,
    ) -> Result<()> {
        let TypeCollectionResult {
            structs,
            enums,
            aliases,
            ..
        } = models;
        let ctx = GeneratorContext::for_pipeline(
            config.naming.clone(),
            commands,
            structs,
            enums,
            aliases,
            info,
            models.unresolved.keys().cloned(),
        )?;
        let channel_aliases = collect_channel_type_aliases(commands, &ctx);
        ctx.validate_channel_aliases(&channel_aliases)?;

        // Generate types.ts — append channel type aliases at the end
        let mut types_content = generate_types_file(structs, enums, aliases, &ctx);
        for (alias_name, inner_ts) in &channel_aliases {
            types_content.push_str(&format!("export type {} = {};\n", alias_name, inner_ts));
        }
        if !channel_aliases.is_empty() {
            types_content.push('\n');
        }

        config.ensure_output_directories()?;
        let (types_path, commands_path) = crate::output::destinations(&config.output, sources)?;
        let commands_content = generate_commands_file(commands, &types_path, &commands_path, &ctx);
        let changed = crate::output::write_pair(
            (&types_path, &types_content),
            (&commands_path, &commands_content),
        )?;
        for (path, changed) in [&config.output.types_file, &config.output.commands_file]
            .into_iter()
            .zip(changed)
        {
            let action = if changed { "Generated" } else { "Unchanged" };
            self.diag.info(format!("{action}: {}", path.display()));
        }
        Ok(())
    }

    /// Step 2.6: detect duplicate `#[tauri::command]` names across the
    /// project. Reports every colliding source file pair-wise so the user
    /// can find them without re-scanning the tree by hand.
    fn check_duplicate_command_names(
        &self,
        commands: &[crate::models::TauriCommand],
    ) -> Result<()> {
        let mut by_name: BTreeMap<&str, Vec<&std::path::Path>> = BTreeMap::new();
        for cmd in commands {
            by_name
                .entry(cmd.name.as_str())
                .or_default()
                .push(cmd.source_file.as_path());
        }

        let duplicates: Vec<_> = by_name
            .iter()
            .filter(|(_, files)| files.len() > 1)
            .collect();

        if duplicates.is_empty() {
            return Ok(());
        }

        self.diag
            .error("Duplicate #[tauri::command] names detected:");
        for (name, files) in &duplicates {
            self.diag
                .error(format!("  '{}' is defined in {} files:", name, files.len()));
            for file in *files {
                self.diag.error(format!("    - {}", file.display()));
            }
        }
        anyhow::bail!(
            "Found {} duplicate command name(s). Rename the Rust functions or use `#[tauri::command(rename = \"...\")]` to give them distinct invoke names.",
            duplicates.len()
        );
    }

    /// Only the outer command Result is unwrapped by Tauri. Framework
    /// arguments such as State and Request come from the invocation itself.
    fn filter_tauri_special_args(&self, commands: &mut [TauriCommand], resolver: &ModuleResolver) {
        for cmd in commands {
            if let Some(result) = cmd
                .return_type
                .as_ref()
                .and_then(|ty| resolver.expand_alias(ty, &cmd.source_file))
                .and_then(|ty| ty.as_command_result())
            {
                cmd.return_type = Some(result);
            }
            cmd.args.retain(|arg| {
                let resolved = resolver.expand_alias(&arg.ty, &cmd.source_file);
                match resolved.as_ref().unwrap_or(&arg.ty) {
                    RustType::Custom { name, .. } | RustType::Unknown(name) => {
                        !known_types::injected(name)
                    }
                    _ => true,
                }
            });
        }
    }
}

#[cfg(test)]
mod expansion_tests;
#[cfg(test)]
mod tests;
