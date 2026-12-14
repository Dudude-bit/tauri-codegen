//! Resolve imported paths before reducing external types to their wire format.

use super::{FileScope, ModuleResolver};
use crate::known_types::JIFF_STRING_TYPES;
use crate::utils::rust_name;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

type Lookup = Result<Option<String>, Vec<PathBuf>>;
use syn::Item;

pub(crate) struct TypeScope<'a> {
    resolver: &'a ModuleResolver,
    pub(crate) module: String,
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

    pub(crate) fn canonical_name(&self, path: &str) -> Lookup {
        let Some((module, name)) = path.rsplit_once("::") else {
            return Ok(None);
        };
        self.member(module, name, &mut HashMap::new())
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

    pub(super) fn resolve_path_in(
        &self,
        module: &str,
        path: &[String],
        seen: &mut HashMap<String, Option<String>>,
    ) -> Lookup {
        let Some((first, rest)) = path.split_first() else {
            return Ok(None);
        };
        let mut current = match first.as_str() {
            "" => return Ok(Some(rest.join("::"))),
            "crate" if module.starts_with(BINARY_ROOT) => BINARY_ROOT.into(),
            "crate" => "crate".into(),
            "self" => module.to_owned(),
            "super" => match module.rsplit_once("::") {
                Some((parent, _)) => parent.to_owned(),
                None => return Ok(None),
            },
            name => self
                .member(module, name, seen)?
                .unwrap_or_else(|| name.to_owned()),
        };
        for name in rest {
            if name == "super" {
                let Some((parent, _)) = current.rsplit_once("::") else {
                    return Ok(None);
                };
                current = parent.to_owned();
            } else if let Some(member) = self.member(&current, name, seen)? {
                current = member;
            } else {
                current.push_str("::");
                current.push_str(name);
            }
        }
        Ok(Some(current))
    }

    fn member(
        &self,
        module: &str,
        name: &str,
        seen: &mut HashMap<String, Option<String>>,
    ) -> Lookup {
        let key = format!("{module}::{name}");
        if self.scopes.contains_key(&key) {
            return Ok(Some(key));
        }
        let Some((file, scope)) = self.scopes.get(module) else {
            return Ok(None);
        };
        if self.duplicate_imports.contains(&key) {
            return Err(vec![file.clone()]);
        }
        if scope.local_types.contains_key(name) {
            return Ok(Some(key));
        }
        if let Some(result) = seen.get(&key) {
            return Ok(result.clone());
        }
        seen.insert(key.clone(), None);
        let result = if let Some(import) = scope.imports.get(name) {
            self.resolve_path_in(module, &import.path, seen)?
        } else {
            let mut found = None;
            for path in &scope.wildcard_imports {
                let Some(source) = self.resolve_path_in(module, path, seen)? else {
                    continue;
                };
                let candidate = format!("{source}::{name}");
                let current = if JIFF_STRING_TYPES.contains(&candidate.as_str())
                    || matches!(
                        candidate.as_str(),
                        "std::time::Duration"
                            | "core::time::Duration"
                            | "tauri::ipc::Channel"
                            | "tauri::ipc::Request"
                            | "tauri::command"
                    ) {
                    candidate
                } else if let Some(member) = self.member(&source, name, seen)? {
                    member
                } else {
                    continue;
                };
                if found.as_ref().is_some_and(|prev| *prev != current) {
                    let sources = found
                        .iter()
                        .chain([&current])
                        .filter_map(|item: &String| {
                            let (module, _) = item.rsplit_once("::")?;
                            self.scopes.get(module).map(|(path, _)| path.clone())
                        })
                        .collect();
                    return Err(sources);
                }
                found = Some(current);
            }
            found
        };
        seen.insert(key, result.clone());
        Ok(result)
    }
}

impl TypeScope<'_> {
    pub(crate) fn child(&self, name: &syn::Ident) -> Self {
        Self {
            resolver: self.resolver,
            module: format!("{}::{}", self.module, rust_name(name)),
        }
    }

    pub(crate) fn reference(&self, path: &syn::Path, resolved: &str) -> String {
        let parts: Vec<_> = path.segments.iter().map(|s| rust_name(&s.ident)).collect();
        if self.resolver.files.is_empty() {
            return parts.join("::");
        }
        // Keep the public alias but qualify it in the scope that defines it.
        let Some((name, prefix)) = parts.split_last() else {
            return String::new();
        };
        if !resolved.starts_with("crate::") || crate::utils::simple_name(resolved) == name {
            return resolved.to_owned();
        }
        let module = self
            .resolver
            .resolve_path_in(&self.module, prefix, &mut HashMap::new())
            .ok()
            .flatten();
        format!("{}::{name}", module.as_deref().unwrap_or(&self.module))
    }

    pub(crate) fn resolve(&self, path: &syn::Path) -> Option<String> {
        let parts: Vec<_> = path.segments.iter().map(|s| rust_name(&s.ident)).collect();
        if path.leading_colon.is_some() {
            return Some(parts.join("::"));
        }
        self.resolver
            .resolve_path_in(&self.module, &parts, &mut HashMap::new())
            // Keep the lexical path until the collector can report an ambiguity
            // with the source locations, and only if the binding is reachable.
            .unwrap_or_else(|_| Some(format!("{}::{}", self.module, parts.join("::"))))
    }
}
