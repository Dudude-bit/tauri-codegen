//! `ModuleResolver` methods that build the scope from Rust source: parsing
//! `use` trees, registering local type definitions, converting file paths to
//! module paths, and tracking cargo-expand-only types.

use crate::parser::{type_parser::visit_definitions, ParseOptions};
use crate::utils::rust_name;
use anyhow::Result;
use std::path::Path;
use syn::{Item, UseTree};

use super::helpers::extract_base_type_name;
use super::{Access, FileScope, ImportedType, ModuleResolver, ModuleScope, Origin, TypeKind};

fn access(vis: &syn::Visibility, module: &str) -> Access {
    match vis {
        syn::Visibility::Public(_) => Access::Public,
        syn::Visibility::Inherited => Access::Private,
        syn::Visibility::Restricted(vis) if vis.path.is_ident("crate") => Access::Public,
        syn::Visibility::Restricted(vis) if vis.path.is_ident("self") => Access::Private,
        syn::Visibility::Restricted(vis) => {
            let mut boundary = module.to_owned();
            for segment in &vis.path.segments {
                match rust_name(&segment.ident).as_str() {
                    "self" => {}
                    "crate" => boundary = "crate".into(),
                    "super" => {
                        if let Some((parent, _)) = boundary.rsplit_once("::") {
                            boundary = parent.to_owned();
                        }
                    }
                    name => {
                        boundary.push_str("::");
                        boundary.push_str(name);
                    }
                }
            }
            Access::Restricted(boundary)
        }
    }
}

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
        self.index_file(path, &syntax.items, base_path, None);
        self.index_definitions(path, &syntax.items);
        Ok(())
    }

    pub(crate) fn index_definitions(&mut self, path: &Path, items: &[Item]) {
        let module = self.type_scope(path).module;
        self.index_definitions_in(path, items, &module);
    }

    pub(crate) fn index_definitions_in(&mut self, path: &Path, items: &[Item], base: &str) {
        let mut definitions = std::mem::take(&mut self.definitions);
        let mut details = std::mem::take(&mut self.details);
        let mut included = std::mem::take(&mut self.included);
        let mut shared_keys = std::mem::take(&mut self.shared_keys);
        let primary = self.type_scope(path).module;
        visit_definitions(
            items,
            path,
            ParseOptions::SOURCE_ALL,
            &self.module_scope(base),
            |module, mut def, info| {
                let key = format!("{module}::{}", def.name());
                if base != primary {
                    shared_keys.insert(key.clone(), key.replacen(base, &primary, 1));
                }
                let values = definitions.entry(def.name().to_owned()).or_default();
                if path == Path::new("<cargo-expand>") {
                    if let Some(scope) = self.scopes.get(module) {
                        def.set_source(&scope.file);
                    }
                }
                if info.include {
                    included.insert(key.clone(), def.source().to_owned());
                }
                details.insert(key.clone(), info);
                values.push((key, def));
            },
        );
        self.definitions = definitions;
        self.details = details;
        self.included = included;
        self.shared_keys = shared_keys;
    }

    // Sharing a file does not imply sharing its wire format. A crate-relative
    // reference can differ between targets, including through nested types.
    pub(crate) fn resolve_shared_types(&mut self) {
        let mut shared = std::mem::take(&mut self.shared_keys);
        while !shared.is_empty() {
            let normalized = |key: &str| {
                let binding = self.lookup(key, Path::new("")).ok()??;
                let mut def = binding.definition?.clone();
                let mut info = self.details.get(binding.key)?.clone();
                info.include = false;
                if let Some(target) = &mut info.rust_alias_target {
                    if let Some(primary) = shared.get(target) {
                        target.clone_from(primary);
                    }
                }
                def.bind_references("", &shared, &mut info);
                let origin = shared.get(binding.key).map_or(binding.key, String::as_str);
                Some((origin.to_owned(), def, info))
            };
            let distinct: Vec<_> = shared
                .iter()
                .filter(|(key, primary)| {
                    !matches!(
                        (normalized(key), normalized(primary)),
                        (Some(a), Some(b)) if a == b
                    )
                })
                .map(|(key, _)| key.clone())
                .collect();
            if distinct.is_empty() {
                break;
            }
            for key in distinct {
                shared.remove(&key);
            }
        }
        self.shared_keys = shared;
    }

    pub(crate) fn merge_expanded_scopes(&mut self, items: &[Item]) {
        let expanded = Self::for_items(items);
        for (module, scope) in expanded.scopes {
            let dest = self.scopes.entry(module).or_default();
            if dest.file.as_os_str().is_empty() {
                dest.file = "<cargo-expand>".into();
            }
            // Mutually exclusive imports may be ambiguous in the unexpanded file.
            dest.names = scope.names;
            dest.globs = scope.globs;
        }
    }

    pub(crate) fn index_shared_module(&mut self, path: &Path, items: &[Item], module: &str) {
        self.index_module(module, items, path, &mut FileScope::default());
        // A public alias is retained in the generated client. Match its two
        // spellings only if they resolve to the same declaration in both targets.
        let primary = self.type_scope(path).module;
        for (key, scope) in &self.scopes {
            if scope.file != path
                || !(key == module
                    || key
                        .strip_prefix(module)
                        .is_some_and(|s| s.starts_with("::")))
            {
                continue;
            }
            for (name, (_, origin)) in &scope.names {
                if matches!(origin, Origin::Import(_)) {
                    let alias = format!("{key}::{name}");
                    self.shared_keys
                        .insert(alias.clone(), alias.replacen(module, &primary, 1));
                }
            }
        }
    }

    pub(crate) fn index_file(
        &mut self,
        path: &Path,
        items: &[Item],
        base_path: &Path,
        module: Option<&str>,
    ) {
        if let Some(previous) = self.files.remove(path) {
            self.scopes.retain(|_, scope| scope.file != path);
            self.included.retain(|_, source| source != path);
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

        let module = module
            .map(str::to_owned)
            .unwrap_or_else(|| self.module_key(&scope, path));
        scope.module_path = module.split("::").map(str::to_owned).collect();
        self.index_module(&module, items, path, &mut scope);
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
        let mut scope = ModuleScope {
            file: path.to_owned(),
            ..Default::default()
        };
        for item in items {
            let local = match item {
                Item::Use(u) => {
                    let mut prefix = Vec::new();
                    if u.leading_colon.is_some() {
                        prefix.push(String::new());
                    }
                    Self::parse_use_tree(&u.tree, &mut prefix, &mut |name, path| {
                        let visibility = access(&u.vis, module);
                        if let Some(name) = name {
                            file.imports
                                .insert(name.clone(), ImportedType { path: path.clone() });
                            let origin = match scope.names.get(&name) {
                                None => Origin::Import(path),
                                Some((_, Origin::Import(previous))) if *previous == path => {
                                    Origin::Import(path)
                                }
                                _ => Origin::Ambiguous,
                            };
                            scope.names.insert(name, (visibility, origin));
                        } else {
                            file.wildcard_imports.push(path.clone());
                            scope.globs.push((visibility, path));
                        }
                    });
                    continue;
                }
                Item::Struct(s) => (rust_name(&s.ident), &s.vis, TypeKind::Struct),
                Item::Enum(e) => (rust_name(&e.ident), &e.vis, TypeKind::Enum),
                Item::Type(t) => {
                    let name = rust_name(&t.ident);
                    if let Some(base_type) = extract_base_type_name(&t.ty) {
                        file.type_aliases.insert(name.clone(), base_type);
                    }
                    (name, &t.vis, TypeKind::Struct)
                }
                Item::Mod(m) => {
                    let name = rust_name(&m.ident);
                    let child = format!("{module}::{name}");
                    scope
                        .names
                        .insert(name, (access(&m.vis, module), Origin::Local));
                    if let Some((_, items)) = &m.content {
                        self.index_module(&child, items, path, file);
                    } else {
                        self.scopes.entry(child).or_default();
                    }
                    continue;
                }
                _ => continue,
            };
            let (name, vis, kind) = local;
            file.local_types.insert(name.clone(), kind);
            scope
                .names
                .insert(name, (access(vis, module), Origin::Local));
        }
        self.scopes.insert(module.to_owned(), scope);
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
                if s == "mod.rs" || (parts.len() == 1 && (s == "lib.rs" || s == "main.rs")) {
                    continue;
                }
                let name = s.trim_end_matches(".rs");
                parts.push(name.to_string());
            }
        }

        parts
    }
}
