//! Module resolver - resolves types based on imports and module structure
//!
//! Handles:
//! - Local type definitions
//! - Explicit imports (use foo::Bar)
//! - Wildcard imports (use foo::*)
//! - Relative paths (super::Bar, crate::foo::Bar)
//! - Ambiguity detection

mod helpers;
mod imports;
mod type_paths;

pub(crate) use type_paths::TypeScope;

use crate::models::RustType;
use crate::utils::simple_name;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::parser::type_parser::{Definition, ModelInfo};
use helpers::are_siblings;

/// Maps alias names to their original type names
type AliasMap = HashMap<String, String>;

/// A module path represented as a list of path segments
type ModulePath = Vec<String>;

/// Result of a type resolution attempt
#[derive(Debug, Clone, PartialEq)]
pub enum ResolutionResult {
    /// Successfully resolved to a single file
    Found(PathBuf),
    /// Successfully resolved with alias mapping (file, original_type_name)
    /// Used when resolving `pub use X as Y` - returns the file and original name X
    FoundWithAlias(PathBuf, String),
    /// Type not found
    NotFound,
    /// Ambiguous: found in multiple files
    Ambiguous(Vec<PathBuf>),
}

/// Represents a parsed file with its imports and local types
#[derive(Debug, Default)]
pub struct FileScope {
    /// Module path (e.g., ["crate", "commands"] for src/commands.rs)
    pub module_path: ModulePath,
    /// Types defined locally in this file (name -> kind)
    pub local_types: HashMap<String, TypeKind>,
    /// Imports: local name -> full path
    pub imports: HashMap<String, ImportedType>,
    /// Wildcard imports (use something::*)
    pub wildcard_imports: Vec<ModulePath>,
    /// Type aliases: alias name -> base type name (e.g., "AppStateMutexed" -> "State")
    pub type_aliases: AliasMap,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TypeKind {
    Struct,
    Enum,
}

#[derive(Debug, Clone)]
pub struct ImportedType {
    /// Full module path (e.g., ["crate", "internal", "UserRole"])
    pub path: ModulePath,
}

/// File metadata for callers, lexical scopes for imports and the parsed
/// declarations grouped by the simple name exposed in TypeScript.
#[derive(Debug, Default)]
pub struct ModuleResolver {
    definitions: HashMap<String, Vec<(String, Definition)>>,
    duplicate_imports: HashSet<String>,
    pub(crate) details: HashMap<String, ModelInfo>,
    scopes: HashMap<String, (PathBuf, FileScope)>,
    files: HashMap<PathBuf, FileScope>,
    type_definitions: HashMap<String, Vec<PathBuf>>,
}

pub(crate) struct Binding<'a> {
    pub key: &'a str,
    pub file: &'a Path,
    pub definition: Option<&'a Definition>,
}

impl ModuleResolver {
    pub fn new() -> Self {
        Self::default()
    }

    /// Source files that define a type with the given simple name. Returns
    /// `None` if the name was never registered. Borrowed slice so callers
    /// don't have to clone.
    pub fn type_definitions_for(&self, name: &str) -> Option<&[PathBuf]> {
        self.type_definitions.get(name).map(|v| v.as_slice())
    }

    /// Read-only access to the scope recorded for a given source file.
    pub fn file_scope(&self, path: &Path) -> Option<&FileScope> {
        self.files.get(path)
    }

    /// Resolve a type name in the context of a specific file.
    pub fn resolve_type(&self, type_path: &str, from_file: &Path) -> ResolutionResult {
        match self.lookup(type_path, from_file) {
            Ok(Some(binding)) => {
                let original = simple_name(binding.key);
                if original == simple_name(type_path) {
                    ResolutionResult::Found(binding.file.into())
                } else {
                    ResolutionResult::FoundWithAlias(binding.file.into(), original.into())
                }
            }
            Ok(None) => ResolutionResult::NotFound,
            Err(files) => ResolutionResult::Ambiguous(files),
        }
    }

    pub(crate) fn lookup(
        &self,
        path: &str,
        from: &Path,
    ) -> Result<Option<Binding<'_>>, Vec<PathBuf>> {
        let scope = self.type_scope(from);
        let parts: Vec<_> = path.split("::").map(str::to_owned).collect();
        let canonical = match self.canonical_name(path)? {
            Some(found) => Some(found),
            None => self.resolve_path_in(&scope.module, &parts, &mut HashMap::new())?,
        };
        let resolved = canonical.as_deref().unwrap_or(path);
        let name = simple_name(resolved);
        let Some(choices) = self.definitions.get(name) else {
            // cargo expand may be the only source of a macro-generated name.
            return Ok(self
                .type_definitions
                .get_key_value(name)
                .and_then(|(key, files)| {
                    files.first().map(|file| Binding {
                        key,
                        file,
                        definition: None,
                    })
                }));
        };
        fn binding((key, def): &(String, Definition)) -> Binding<'_> {
            Binding {
                key,
                file: def.source(),
                definition: Some(def),
            }
        }
        if let Some(found) = choices.iter().find(|(key, _)| key == resolved) {
            return Ok(Some(binding(found)));
        }
        if resolved.contains("::") {
            let candidate = format!("crate::{resolved}");
            return Ok(choices
                .iter()
                .find(|(key, _)| key == &candidate)
                .map(binding));
        }
        if let [only] = choices.as_slice() {
            return Ok(Some(binding(only)));
        }
        // Some standalone inputs contain declarations but no mod statements.
        // Prefer one unambiguous sibling before reporting competing sources.
        if let Some(current) = self.files.get(from) {
            let relative = self
                .normalize_relative_path(&parts, &current.module_path)
                .join("::");
            if let Some(found) = choices.iter().find(|(key, _)| key == &relative) {
                return Ok(Some(binding(found)));
            }
            let mut siblings = choices.iter().filter(|(_, def)| {
                self.file_scope(def.source())
                    .is_some_and(|other| are_siblings(&current.module_path, &other.module_path))
            });
            if let (Some(only), None) = (siblings.next(), siblings.next()) {
                return Ok(Some(binding(only)));
            }
        }
        Err(choices.iter().map(|(_, d)| d.source().to_owned()).collect())
    }

    fn normalize_relative_path(&self, relative: &[String], module: &[String]) -> Vec<String> {
        if relative.first().is_some_and(|s| s == "crate") {
            return relative.to_vec();
        }
        let mut path = module.to_vec();
        for segment in relative {
            match segment.as_str() {
                "super" if path.len() > 1 => {
                    path.pop();
                }
                "self" | "super" => {}
                _ => path.push(segment.clone()),
            }
        }
        path
    }

    /// Follow type aliases to their final base name. A cycle has no target.
    pub fn resolve_alias_target(&self, name: &str, from_file: &Path) -> Option<String> {
        self.alias_path(name, from_file)
            .map(|p| simple_name(&p).to_owned())
    }

    pub(crate) fn alias_path(&self, name: &str, from_file: &Path) -> Option<String> {
        let mut seen = HashSet::new();
        let mut file = from_file;
        let mut target = name.to_owned();
        while let Ok(Some(binding)) = self.lookup(&target, file) {
            let Some(Definition::Alias(alias)) = binding.definition else {
                break;
            };
            if !seen.insert(binding.key) {
                return None;
            }
            file = binding.file;
            target = match &alias.target {
                RustType::Custom { name, .. }
                | RustType::Primitive(name)
                | RustType::Generic(name) => name.clone(),
                _ => self
                    .file_scope(file)?
                    .type_aliases
                    .get(&alias.name)?
                    .clone(),
            };
            if target.starts_with("tauri::") {
                break;
            }
        }
        (!seen.is_empty()).then_some(target)
    }
}

#[cfg(test)]
mod tests;
