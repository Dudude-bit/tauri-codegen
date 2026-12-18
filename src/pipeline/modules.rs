//! Map out-of-line modules before resolving imports. A file's directory
//! alone does not identify its Rust module when #[path] or binaries are used.

use crate::config::InputConfig;
use crate::scanner::Scanner;
use crate::utils::{rust_name, string_value};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use syn::Item;

type Sources = BTreeMap<PathBuf, Vec<Item>>;

pub(super) struct Targets {
    pub library: PathBuf,
    pub library_name: Option<String>,
    base: PathBuf,
    autobins: bool,
    binaries: HashSet<PathBuf>,
}

impl Targets {
    pub fn discover(input: &InputConfig) -> Result<Self> {
        let mut targets = Self {
            library: input.source_dir.join("lib.rs"),
            library_name: None,
            base: input.source_dir.clone(),
            autobins: true,
            binaries: HashSet::new(),
        };
        let Some(manifest) = input.manifest().filter(|path| path.is_file()) else {
            return Ok(targets);
        };
        let src = std::fs::read_to_string(&manifest)
            .with_context(|| format!("Cannot read {}", manifest.display()))?;
        let config: toml::Value =
            toml::from_str(&src).with_context(|| format!("Cannot parse {}", manifest.display()))?;
        let package = config.get("package");
        let src = manifest.parent().unwrap_or(Path::new("")).join("src");
        if src.is_dir() {
            targets.base = relative_to_root(&input.source_dir, src);
            targets.library = targets.base.join("lib.rs");
        }
        targets.autobins = package
            .and_then(|p| p.get("autobins"))
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        targets.library_name = config
            .get("lib")
            .and_then(|lib| lib.get("name"))
            .or_else(|| package.and_then(|p| p.get("name")))
            .and_then(|v| v.as_str())
            .map(|s| s.replace('-', "_"));
        let path = |target: &toml::Value| {
            let file = target.get("path")?.as_str()?;
            let path = manifest.parent()?.join(file);
            Some(relative_to_root(&input.source_dir, path))
        };
        if let Some(lib) = config.get("lib").and_then(path) {
            targets.library = lib;
        }
        if let Some(bins) = config.get("bin").and_then(|v| v.as_array()) {
            for bin in bins {
                if let Some(file) = path(bin) {
                    targets.binaries.insert(file);
                } else if let Some(name) = bin.get("name").and_then(|v| v.as_str()) {
                    let dir = targets.base.join("bin");
                    targets.binaries.insert(dir.join(format!("{name}.rs")));
                    targets.binaries.insert(dir.join(name).join("main.rs"));
                    if package.and_then(|p| p.get("name")).and_then(|v| v.as_str()) == Some(name) {
                        targets.binaries.insert(targets.base.join("main.rs"));
                    }
                }
            }
        }
        Ok(targets)
    }
}

// Keep the spelling used by WalkDir even if a #[path] contains "..".
fn relative_to_root(root: &Path, path: PathBuf) -> PathBuf {
    if let (Ok(root_abs), Ok(abs)) = (root.canonicalize(), path.canonicalize()) {
        if let Ok(relative) = abs.strip_prefix(root_abs) {
            return root.join(relative);
        }
    }
    path
}

#[derive(Default)]
pub(super) struct Modules {
    pub names: HashMap<PathBuf, Vec<String>>,
    external: HashMap<String, Vec<PathBuf>>,
    inline: HashSet<String>,
    expanded_paths: HashMap<String, Option<String>>,
}

fn path_attribute(module: &syn::ItemMod) -> Option<String> {
    module
        .attrs
        .iter()
        .find(|a| a.path().is_ident("path"))
        .and_then(|a| string_value(&a.meta))
}

impl Modules {
    fn expanded_paths(&mut self, parent: &str, items: &[Item]) {
        for item in items {
            let Item::Mod(module) = item else { continue };
            let key = format!("{parent}::{}", rust_name(&module.ident));
            self.expanded_paths
                .insert(key.clone(), path_attribute(module));
            if let Some((_, inner)) = &module.content {
                self.expanded_paths(&key, inner);
            }
        }
    }

    pub fn filter_expanded(
        &self,
        items: &mut Vec<Item>,
        root: &Path,
        scanner: &Scanner,
        skip_root: bool,
        active_files: impl FnOnce() -> Result<HashSet<PathBuf>>,
    ) -> Result<()> {
        let excluded = |path: &Path| scanner.is_excluded(path.strip_prefix(root).unwrap_or(path));
        let ambiguous = self.external.iter().any(|(key, files)| {
            (self.inline.contains(key) || files.len() > 1)
                && (skip_root || files.iter().any(|file| excluded(file)))
        });
        let active = ambiguous.then(active_files).transpose()?;
        let mut external = HashMap::new();
        for (key, files) in &self.external {
            for file in files {
                if self.inline.contains(key) || files.len() > 1 {
                    if let Some(active) = &active {
                        if !file.canonicalize().is_ok_and(|f| active.contains(&f)) {
                            continue;
                        }
                    }
                }
                external.insert(key.as_str(), excluded(file));
            }
        }
        filter(items, "crate", skip_root, &external);
        Ok(())
    }

    pub fn from_sources(
        sources: &Sources,
        root: &Path,
        targets: &Targets,
        expanded: Option<&syn::File>,
    ) -> Result<Self> {
        let mut modules = Self::default();
        if let Some(syntax) = expanded {
            modules.expanded_paths.insert("crate".into(), None);
            modules.expanded_paths("crate", &syntax.items);
        }
        let lib = &targets.library;
        let main = targets.base.join("main.rs");
        let bin = targets.base.join("bin");
        let mut pending = Vec::new();
        for path in sources.keys() {
            let is_bin = path.strip_prefix(&bin).is_ok_and(|p| {
                p.components().count() == 1
                    || (p.components().count() == 2 && p.ends_with("main.rs"))
            });
            let binary =
                (targets.autobins && (path == &main || is_bin)) || targets.binaries.contains(path);
            let key = if path == lib
                || (binary && path == &main && !sources.contains_key(lib) && expanded.is_none())
            {
                "crate".to_string()
            } else if binary {
                let relative = path.strip_prefix(root).unwrap_or(path).to_string_lossy();
                format!("crate::{}", relative.replace('\\', "/"))
            } else {
                continue;
            };
            pending.push((path.clone(), key, path.parent().unwrap_or(root).to_owned()));
        }
        pending.sort_by_key(|(_, key, _)| key == "crate");
        while let Some((path, key, dir)) = pending.pop() {
            let names = modules.names.entry(path.clone()).or_default();
            if names.iter().any(|name| {
                name == &key || key.strip_prefix(name).is_some_and(|s| s.starts_with("::"))
            }) {
                continue;
            }
            names.push(key.clone());
            let omitted;
            let items = if let Some(items) = sources.get(&path) {
                items
            } else if expanded.is_some()
                && path.is_file()
                && sources.keys().any(|p| p.starts_with(&dir))
                && path.canonicalize()?.starts_with(root.canonicalize()?)
            {
                // The parent file can be excluded while its children are scanned.
                // Read only the module layout, never its models or commands.
                omitted = syn::parse_file(&std::fs::read_to_string(&path)?)
                    .with_context(|| format!("Cannot locate modules in {}", path.display()))?;
                &omitted.items
            } else {
                continue;
            };
            modules.visit(
                root,
                items,
                &key,
                &dir,
                path.parent().unwrap_or(root),
                &mut pending,
            );
        }
        Ok(modules)
    }

    fn visit(
        &mut self,
        root: &Path,
        items: &[Item],
        parent: &str,
        dir: &Path,
        attr_dir: &Path,
        pending: &mut Vec<(PathBuf, String, PathBuf)>,
    ) {
        for item in items {
            let Item::Mod(module) = item else { continue };
            let name = rust_name(&module.ident);
            let key = format!("{parent}::{name}");
            let path = match self.expanded_paths.get(&key) {
                Some(active) => active.clone(),
                None if self.expanded_paths.contains_key(parent) => continue,
                None => path_attribute(module),
            }
            .map(|p| relative_to_root(root, attr_dir.join(p)));
            if let Some((_, inner)) = &module.content {
                self.inline.insert(key.clone());
                let child = path.unwrap_or_else(|| dir.join(name));
                self.visit(root, inner, &key, &child, &child, pending);
                continue;
            }
            let (file, child) = if let Some(path) = path {
                let child = path.parent().unwrap_or(dir).to_owned();
                (path, child)
            } else {
                let child = dir.join(name);
                let file = child.with_extension("rs");
                let file = if file.is_file() {
                    file
                } else {
                    child.join("mod.rs")
                };
                (file, child)
            };
            self.external
                .entry(key.clone())
                .or_default()
                .push(file.clone());
            pending.push((file, key, child));
        }
    }
}

fn filter(items: &mut Vec<Item>, parent: &str, skip_file: bool, external: &HashMap<&str, bool>) {
    items.retain_mut(|item| {
        let Item::Mod(module) = item else {
            return !skip_file;
        };
        let key = format!("{parent}::{}", rust_name(&module.ident));
        let skip = external.get(key.as_str()).copied().unwrap_or(skip_file);
        if let Some((_, inner)) = &mut module.content {
            filter(inner, &key, skip, external);
            return !skip || !inner.is_empty();
        }
        !skip
    });
}
