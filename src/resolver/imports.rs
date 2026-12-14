//! `ModuleResolver` methods that build the scope from Rust source: parsing
//! `use` trees, registering local type definitions, converting file paths to
//! module paths, and tracking cargo-expand-only types.

use crate::parser::{type_parser::visit_definitions, ParseOptions};
use crate::utils::rust_name;
use anyhow::Result;
use std::path::Path;
use syn::{Item, UseTree};

use super::helpers::extract_base_type_name;
use super::{FileScope, ImportedType, ModuleResolver, TypeKind};

impl ModuleResolver {
    /// Register a type from cargo expand output, but ONLY if it doesn't already exist
    /// in type_definitions from a real source file.
    ///
    /// This prevents the "ambiguous type" bug where types defined in source files
    /// would get a duplicate entry from cargo-expand, while still allowing
    /// macro-generated types (that don't exist in source) to be resolved.
    pub fn register_expanded_type_if_missing(&mut self, type_name: &str, source_path: &Path) {
        // Only register if this type hasn't been seen in any source file
        if !self.type_definitions.contains_key(type_name) {
            self.type_definitions
                .entry(type_name.to_string())
                .or_default()
                .push(source_path.to_path_buf());
        }
    }

    /// Parse a file and extract its scope (imports, local types, submodules)
    pub fn parse_file(&mut self, path: &Path, content: &str, base_path: &Path) -> Result<()> {
        let syntax = syn::parse_file(content)?;
        self.index_file(path, &syntax.items, base_path);
        self.index_definitions(path, &syntax.items);
        Ok(())
    }

    pub(crate) fn index_definitions(&mut self, path: &Path, items: &[Item]) {
        let mut definitions = std::mem::take(&mut self.definitions);
        let mut details = std::mem::take(&mut self.details);
        visit_definitions(
            items,
            path,
            ParseOptions::SOURCE_ALL,
            self,
            |module, def, info| {
                let key = format!("{module}::{}", def.name());
                let values = definitions.entry(def.name().to_owned()).or_default();
                if path == Path::new("<cargo-expand>")
                    && values.iter().any(|(item, _)| *item == key)
                {
                    return;
                }
                details.insert(key.clone(), info);
                values.push((key, def));
            },
        );
        self.definitions = definitions;
        self.details = details;
    }

    // Resolve generated items in their own modules, while source declarations
    // retain their original serde attributes and file locations.
    pub(crate) fn merge_expanded_scopes(&mut self, items: &[Item]) {
        let expanded = Self::for_items(items);
        for (module, (_, scope)) in expanded.scopes {
            let (_, dest) = self
                .scopes
                .entry(module)
                .or_insert_with(|| ("<cargo-expand>".into(), FileScope::default()));
            dest.local_types.extend(scope.local_types);
            for (key, import) in scope.imports {
                dest.imports.entry(key).or_insert(import);
            }
            for glob in scope.wildcard_imports {
                if !dest.wildcard_imports.contains(&glob) {
                    dest.wildcard_imports.push(glob);
                }
            }
        }
    }

    pub(crate) fn index_file(&mut self, path: &Path, items: &[Item], base_path: &Path) {
        if let Some(previous) = self.files.remove(path) {
            self.duplicate_imports.retain(|key| {
                !key.rsplit_once("::").is_some_and(|(module, _)| {
                    self.scopes
                        .get(module)
                        .is_some_and(|(source, _)| source == path)
                })
            });
            self.scopes.retain(|_, (source, _)| source != path);
            for name in previous.local_types.keys() {
                if let Some(files) = self.type_definitions.get_mut(name) {
                    files.retain(|file| file != path);
                    if files.is_empty() {
                        self.type_definitions.remove(name);
                    }
                }
                if let Some(definitions) = self.definitions.get_mut(name) {
                    definitions.retain(|(key, def)| {
                        if def.source() == path {
                            self.details.remove(key);
                            false
                        } else {
                            true
                        }
                    });
                    if definitions.is_empty() {
                        self.definitions.remove(name);
                    }
                }
            }
        }
        let mut scope = FileScope {
            module_path: self.path_to_module(path, base_path),
            ..Default::default()
        };

        self.index_module(&self.module_key(&scope, path), items, path, &mut scope);
        for name in scope.local_types.keys() {
            self.register_type_definition(name, path);
        }

        self.files.insert(path.to_path_buf(), scope);
    }

    /// Keep lexical imports separate. The existing file-level index still
    /// collects every definition reachable in a source file.
    pub(super) fn index_module(
        &mut self,
        module: &str,
        items: &[Item],
        path: &Path,
        file: &mut FileScope,
    ) {
        let mut scope = FileScope::default();
        for item in items {
            match item {
                Item::Use(u) => {
                    let mut prefix = Vec::new();
                    if u.leading_colon.is_some() {
                        prefix.push(String::new());
                    }
                    Self::parse_use_tree(&u.tree, &mut prefix, &mut |name, path| {
                        if let Some(name) = name {
                            let import = ImportedType { path };
                            if let Some(previous) = scope.imports.get(&name) {
                                if previous.path != import.path {
                                    self.duplicate_imports.insert(format!("{module}::{name}"));
                                }
                            }
                            scope.imports.insert(name, import);
                        } else {
                            scope.wildcard_imports.push(path);
                        }
                    });
                }
                Item::Struct(s) => {
                    scope
                        .local_types
                        .insert(rust_name(&s.ident), TypeKind::Struct);
                }
                Item::Enum(e) => {
                    scope
                        .local_types
                        .insert(rust_name(&e.ident), TypeKind::Enum);
                }
                Item::Type(t) => {
                    let name = rust_name(&t.ident);
                    scope.local_types.insert(name.clone(), TypeKind::Struct);
                    if let Some(base_type) = extract_base_type_name(&t.ty) {
                        scope.type_aliases.insert(name, base_type);
                    }
                }
                Item::Mod(m) => {
                    let child = format!("{module}::{}", rust_name(&m.ident));
                    if let Some((_, items)) = &m.content {
                        self.index_module(&child, items, path, file);
                    } else {
                        self.scopes.entry(child).or_default();
                    }
                }
                _ => {}
            }
        }
        file.local_types.extend(scope.local_types.clone());
        file.imports.extend(scope.imports.clone());
        file.wildcard_imports.extend(scope.wildcard_imports.clone());
        file.type_aliases.extend(scope.type_aliases.clone());
        self.scopes
            .insert(module.to_owned(), (path.to_path_buf(), scope));
    }

    /// Register a type definition, avoiding duplicates
    pub(super) fn register_type_definition(&mut self, name: &str, path: &Path) {
        let locations = self.type_definitions.entry(name.to_string()).or_default();
        let path_buf = path.to_path_buf();
        if !locations.contains(&path_buf) {
            locations.push(path_buf);
        }
    }

    fn parse_use_tree(
        tree: &UseTree,
        prefix: &mut Vec<String>,
        register: &mut impl FnMut(Option<String>, Vec<String>),
    ) {
        match tree {
            UseTree::Path(path) => {
                prefix.push(rust_name(&path.ident));
                Self::parse_use_tree(&path.tree, prefix, register);
                prefix.pop();
            }
            UseTree::Name(_) | UseTree::Rename(_) => {
                let (ident, alias) = match tree {
                    UseTree::Name(name) => (&name.ident, None),
                    UseTree::Rename(rename) => (&rename.ident, Some(rust_name(&rename.rename))),
                    _ => unreachable!(),
                };
                let mut path = prefix.clone();
                if ident != "self" || path.is_empty() {
                    path.push(rust_name(ident));
                }
                register(alias.or_else(|| path.last().cloned()), path);
            }
            UseTree::Glob(_) => register(None, prefix.clone()),
            UseTree::Group(group) => {
                for item in &group.items {
                    Self::parse_use_tree(item, prefix, register);
                }
            }
        }
    }

    /// Convert file path to module path
    pub(super) fn path_to_module(&self, path: &Path, base_path: &Path) -> Vec<String> {
        let relative = path.strip_prefix(base_path).unwrap_or(path);
        let mut parts: Vec<String> = vec!["crate".to_string()];

        for component in relative.components() {
            if let std::path::Component::Normal(s) = component {
                let s = s.to_string_lossy();
                if s == "mod.rs" || s == "lib.rs" || s == "main.rs" {
                    continue;
                }
                let name = s.trim_end_matches(".rs");
                parts.push(name.to_string());
            }
        }

        parts
    }
}
