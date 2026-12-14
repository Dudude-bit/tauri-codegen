//! Resolve imported paths before reducing external types to their wire format.

use super::{FileScope, ModuleResolver, ResolutionResult};
use crate::known_types::JIFF_STRING_TYPES;
use std::collections::HashMap;
use std::path::Path;
use syn::Item;

pub(crate) struct TypeScope<'a> {
    resolver: &'a ModuleResolver,
    module: String,
}

const BINARY_ROOT: &str = "crate::main.rs";

impl ModuleResolver {
    // The two crate roots of a Tauri app can declare different imports.
    // A module in its own file follows the root that declares it.
    pub(super) fn module_key(&self, scope: &FileScope, file: &Path) -> String {
        if scope.module_path == ["crate"]
            && file.ends_with("main.rs")
            && self.files.contains_key(&file.with_file_name("lib.rs"))
        {
            return BINARY_ROOT.into();
        }
        if let Some(top) = scope.module_path.get(1) {
            if self.scopes.contains_key(&format!("{BINARY_ROOT}::{top}"))
                && !self.scopes.contains_key(&format!("crate::{top}"))
            {
                return format!("{BINARY_ROOT}::{}", scope.module_path[1..].join("::"));
            }
        }
        scope.module_path.join("::")
    }

    pub(super) fn scoped_type(&self, path: &str) -> Option<ResolutionResult> {
        let (module, name) = path.rsplit_once("::")?;
        let target = self.member(module, name, &mut HashMap::new())?;
        let (owner, original) = target.rsplit_once("::")?;
        let (source, scope) = self.scopes.get(owner)?;
        if !scope.local_types.contains_key(original) {
            return None;
        }
        Some(if original == name {
            ResolutionResult::Found(source.clone())
        } else {
            ResolutionResult::FoundWithAlias(source.clone(), original.to_owned())
        })
    }

    pub(crate) fn for_items(items: &[Item]) -> Self {
        let mut resolver = Self::new();
        resolver.index_module("crate", items, Path::new(""), &mut FileScope::default());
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
                .map(|s| self.module_key(s, file))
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
            "crate" if module.starts_with(BINARY_ROOT) => BINARY_ROOT.into(),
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
        let (_, scope) = self.scopes.get(module)?;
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

    pub(crate) fn reference(&self, path: &syn::Path, resolved: &str) -> String {
        let parts: Vec<_> = path.segments.iter().map(|s| s.ident.to_string()).collect();
        if self.resolver.files.is_empty() || !resolved.starts_with("crate::") {
            return parts.join("::");
        }
        // Keep the public alias but qualify it in the scope that defines it.
        let Some((name, prefix)) = parts.split_last() else {
            return String::new();
        };
        if crate::utils::simple_name(resolved) == name {
            return resolved.to_owned();
        }
        let module = self
            .resolver
            .resolve_path_in(&self.module, prefix, &mut HashMap::new());
        format!("{}::{name}", module.as_deref().unwrap_or(&self.module))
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
