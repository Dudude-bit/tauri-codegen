//! Resolve imported paths before reducing external types to their wire format.

use super::{FileScope, ModuleResolver, Origin};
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

// Binary targets use a source filename as their first (non-Rust) segment.
fn crate_root(module: &str) -> &str {
    if let Some(root) = module
        .strip_prefix("crate::")
        .and_then(|s| s.split("::").next())
    {
        if root.ends_with(".rs") {
            return &module[.."crate::".len() + root.len()];
        }
    }
    "crate"
}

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
        self.module_scope("crate")
    }

    pub(crate) fn module_scope(&self, module: &str) -> TypeScope<'_> {
        TypeScope {
            resolver: self,
            module: module.into(),
        }
    }

    pub(crate) fn type_scope(&self, file: &Path) -> TypeScope<'_> {
        TypeScope {
            resolver: self,
            module: self
                .file_scope(file)
                .map(|s| s.module_path.join("::"))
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
            "" => return Ok(Some(path.join("::"))),
            "crate" => crate_root(module).into(),
            "self" => module.to_owned(),
            "super" => match module.rsplit_once("::") {
                Some((parent, _)) => parent.to_owned(),
                None => return Ok(None),
            },
            name => match self.member(module, name, seen)? {
                Some(found) => found,
                None if crate_root(module) != "crate"
                    && self.library_name.as_deref() == Some(name) =>
                {
                    "crate".into()
                }
                None => name.to_owned(),
            },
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
        self.visible_member(module, name, module, seen)
    }

    fn visible_member(
        &self,
        module: &str,
        name: &str,
        caller: &str,
        seen: &mut HashMap<String, Option<String>>,
    ) -> Lookup {
        let key = format!("{module}::{name}");
        let Some(scope) = self.scopes.get(module) else {
            return Ok(self.scopes.contains_key(&key).then_some(key));
        };
        let binding = scope.names.get(name);
        if let Some((access, origin)) = binding {
            if !access.allows(module, caller) {
                return Ok(None);
            }
            match origin {
                Origin::Local => return Ok(Some(key)),
                Origin::Ambiguous => return Err(vec![scope.file.clone()]),
                Origin::Import(_) => {}
            }
        } else if self.scopes.contains_key(&key) && module == caller {
            return Ok(Some(key));
        }
        // Cyclic public re-exports may return to a module through a different caller.
        let lookup = if caller == module {
            key
        } else {
            format!("{key}@{caller}")
        };
        if let Some(result) = seen.get(&lookup) {
            return Ok(result.clone());
        }
        seen.insert(lookup.clone(), None);
        let result = if let Some((_, Origin::Import(path))) = binding {
            self.resolve_path_in(module, path, seen)?
        } else {
            let mut found = None;
            for (access, path) in &scope.globs {
                if !access.allows(module, caller) {
                    continue;
                }
                let Some(source) = self.resolve_path_in(module, path, seen)? else {
                    continue;
                };
                let source = source.trim_start_matches("::");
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
                } else if let Some(member) = self.visible_member(source, name, module, seen)? {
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
                            self.scopes.get(module).map(|scope| scope.file.clone())
                        })
                        .collect();
                    return Err(sources);
                }
                found = Some(current);
            }
            found
        };
        seen.insert(lookup, result.clone());
        Ok(result)
    }
}

impl TypeScope<'_> {
    pub(crate) fn is_binary(&self) -> bool {
        crate_root(&self.module) != "crate"
    }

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
        // A qualified path left outside crate:: was resolved in the
        // originating module. A later root lookup must not rebind it.
        if path.leading_colon.is_some()
            || (resolved.contains("::") && !resolved.starts_with("crate::"))
        {
            return format!("::{}", resolved.trim_start_matches("::"));
        }
        if !resolved.contains("::")
            && self
                .resolver
                .scopes
                .get(&self.module)
                .is_some_and(|scope| !scope.globs.is_empty())
        {
            // An unresolved glob may refer to a dependency that is not indexed.
            // Never borrow an unrelated declaration elsewhere in the source tree.
            return format!("{}::{resolved}", self.module);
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
            .map(|origin| match origin.strip_prefix("::") {
                Some(path) if crate::known_types::known_origin(path) => path.to_owned(),
                _ => origin,
            })
    }
}
