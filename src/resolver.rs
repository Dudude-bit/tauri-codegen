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

use crate::models::{RustType, RustTypeAlias};
use crate::utils::simple_name;
use std::collections::{BTreeMap, HashMap};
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
    pub(crate) library_name: Option<String>,
    pub(crate) shared_keys: HashMap<String, String>,
    definitions: HashMap<String, Vec<(String, Definition)>>,
    pub(crate) included: BTreeMap<String, PathBuf>,
    pub(crate) details: HashMap<String, ModelInfo>,
    scopes: HashMap<String, ModuleScope>,
    files: HashMap<PathBuf, FileScope>,
    type_definitions: HashMap<String, Vec<PathBuf>>,
}

#[derive(Debug, Default)]
struct ModuleScope {
    file: PathBuf,
    names: HashMap<String, (Access, Origin)>,
    globs: Vec<(Access, ModulePath)>,
}

#[derive(Debug)]
enum Origin {
    Local,
    Import(ModulePath),
    Ambiguous,
}

#[derive(Debug, PartialEq, Eq)]
enum Access {
    Public,
    Private,
    Restricted(String),
}

impl Access {
    fn allows(&self, module: &str, caller: &str) -> bool {
        let boundary = match self {
            Self::Public => return true,
            Self::Private => module,
            Self::Restricted(path) => path.as_str(),
        };
        caller == boundary
            || caller
                .strip_prefix(boundary)
                .is_some_and(|rest| rest.starts_with("::"))
    }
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
        if path.starts_with("::") {
            return Ok(None);
        }
        let scope = self.type_scope(from);
        let parts: Vec<_> = path.split("::").map(str::to_owned).collect();
        let canonical = match self.canonical_name(path)? {
            Some(found) => Some(found),
            None => self.resolve_path_in(&scope.module, &parts, &mut HashMap::new())?,
        };
        let resolved = canonical.as_deref().unwrap_or(path);
        let resolved = self
            .shared_keys
            .get(resolved)
            .map_or(resolved, String::as_str);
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
        let exact = |path: &str| {
            let mut matches = choices.iter().filter(|(key, _)| key == path);
            let first = matches.next();
            if matches.next().is_some() {
                return Err(choices
                    .iter()
                    .filter(|(key, _)| key == path)
                    .map(|(_, def)| def.source().to_path_buf())
                    .collect::<Vec<_>>());
            }
            Ok(first.map(binding))
        };
        if let Some(found) = exact(resolved)? {
            return Ok(Some(found));
        }
        if resolved.contains("::") {
            return Ok(None);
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
            if let Some(found) = exact(&relative)? {
                return Ok(Some(found));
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

    pub(crate) fn expand_alias(&self, ty: &RustType, from: &Path) -> Option<RustType> {
        let mut file = from;
        RustTypeAlias::expand(ty, |name| {
            let binding = self.lookup(name, file).ok()??;
            let Definition::Alias(alias) = binding.definition? else {
                return None;
            };
            file = binding.file;
            Some((binding.key, alias, &self.details.get(binding.key)?.defaults))
        })
    }

    /// Follow type aliases to their final base name. A cycle has no target.
    pub fn resolve_alias_target(&self, name: &str, from_file: &Path) -> Option<String> {
        let mut visited = std::collections::HashSet::new();
        let mut target = name;
        let mut file = from_file;
        while let Some(binding) = self.lookup(target, file).ok()? {
            if !matches!(binding.definition, Some(Definition::Alias(_))) {
                break;
            }
            if !visited.insert(binding.key) {
                return None;
            }
            target = self
                .details
                .get(binding.key)?
                .rust_alias_target
                .as_deref()?;
            file = binding.file;
        }
        (!visited.is_empty()).then(|| simple_name(target).to_owned())
    }
}

#[cfg(test)]
mod tests;
