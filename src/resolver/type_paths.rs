//! Resolve imported paths before reducing external types to their wire format.

use super::{FileScope, ModuleResolver};
use crate::known_types::JIFF_STRING_TYPES;
use std::collections::HashMap;
use std::path::Path;
use syn::Item;

pub(crate) struct TypeScope<'a> {
    resolver: &'a ModuleResolver,
    module: String,
}

impl FileScope {
    pub(super) fn module_key(&self, file: &Path) -> String {
        // Tauri apps often have both roots in src/. The binary's imports
        // must not replace the library's when main.rs is scanned last.
        if self.module_path == ["crate"]
            && file.ends_with("main.rs")
            && file.with_file_name("lib.rs").is_file()
        {
            return "crate::main.rs".into();
        }
        self.module_path.join("::")
    }
}

impl ModuleResolver {
    pub(crate) fn for_items(items: &[Item]) -> Self {
        let mut resolver = Self::new();
        resolver.index_module("crate", items, &mut FileScope::default());
        resolver
    }

    pub(crate) fn root_scope(&self) -> TypeScope<'_> {
        TypeScope {
            resolver: self,
            module: "crate".into(),
        }
    }

    pub(crate) fn type_scope(&self, file: &Path) -> TypeScope<'_> {
        TypeScope {
            resolver: self,
            module: self
                .file_scope(file)
                .map(|s| s.module_key(file))
                .unwrap_or_else(|| "crate".into()),
        }
    }

    fn resolve_path_in(
        &self,
        module: &str,
        path: &[String],
        seen: &mut HashMap<String, Option<String>>,
    ) -> Option<String> {
        let (first, rest) = path.split_first()?;
        let mut current = match first.as_str() {
            "" => return Some(rest.join("::")),
            "crate" if module.starts_with("crate::main.rs") => "crate::main.rs".into(),
            "crate" => "crate".into(),
            "self" => module.to_owned(),
            "super" => module.rsplit_once("::")?.0.to_owned(),
            name => self
                .member(module, name, seen)
                .unwrap_or_else(|| name.to_owned()),
        };
        for name in rest {
            if name == "super" {
                current = current.rsplit_once("::")?.0.to_owned();
            } else if self.scopes.contains_key(&current) {
                current = self.member(&current, name, seen)?;
            } else {
                current.push_str("::");
                current.push_str(name);
            }
        }
        Some(current)
    }

    fn member(
        &self,
        module: &str,
        name: &str,
        seen: &mut HashMap<String, Option<String>>,
    ) -> Option<String> {
        let scope = self.scopes.get(module)?;
        let key = format!("{module}::{name}");
        if scope.local_types.contains_key(name) || self.scopes.contains_key(&key) {
            return Some(key);
        }
        if let Some(result) = seen.get(&key) {
            return result.clone();
        }
        // Glob imports may refer back to each other. Visit each binding once.
        seen.insert(key.clone(), None);
        let result = if let Some(import) = scope.imports.get(name) {
            self.resolve_path_in(module, &import.path, seen)
        } else {
            scope.wildcard_imports.iter().find_map(|path| {
                let source = self.resolve_path_in(module, path, seen)?;
                let candidate = format!("{source}::{name}");
                if JIFF_STRING_TYPES.contains(&candidate.as_str()) {
                    Some(candidate)
                } else {
                    self.member(&source, name, seen)
                }
            })
        };
        seen.insert(key, result.clone());
        result
    }
}

impl TypeScope<'_> {
    pub(crate) fn child(&self, name: &syn::Ident) -> Self {
        Self {
            resolver: self.resolver,
            module: format!("{}::{name}", self.module),
        }
    }

    pub(crate) fn resolve(&self, path: &syn::Path) -> Option<String> {
        let parts: Vec<_> = path.segments.iter().map(|s| s.ident.to_string()).collect();
        if path.leading_colon.is_some() {
            return Some(parts.join("::"));
        }
        self.resolver
            .resolve_path_in(&self.module, &parts, &mut HashMap::new())
    }
}
