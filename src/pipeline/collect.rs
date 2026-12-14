//! Follow the type graph from command signatures. A Rust declaration is
//! identified by its module path, while TypeScript has one flat namespace.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use crate::diagnostics::Diagnostics;
use crate::models::{RustEnum, RustStruct, RustType, RustTypeAlias, TauriCommand};
use crate::parser::{
    type_parser::{Definition, ModelInfo},
    ParsedTypes,
};
use crate::resolver::ModuleResolver;
use crate::utils::simple_name;

#[derive(Default)]
pub struct TypeCollectionResult {
    pub structs: Vec<RustStruct>,
    pub enums: Vec<RustEnum>,
    pub aliases: Vec<RustTypeAlias>,
    pub conflicts: HashMap<String, Vec<PathBuf>>,
    pub unresolved: HashMap<String, PathBuf>,
}

pub fn collect_reachable_types(
    commands: &[TauriCommand],
    resolver: &ModuleResolver,
    expanded_types: Option<&ParsedTypes>,
    diag: &Diagnostics,
) -> TypeCollectionResult {
    collect_models(commands, resolver, expanded_types, diag).models
}

pub(super) struct Collected {
    pub models: TypeCollectionResult,
    pub info: HashMap<String, ModelInfo>,
}

pub(super) fn collect_models(
    commands: &[TauriCommand],
    resolver: &ModuleResolver,
    expanded_types: Option<&ParsedTypes>,
    diag: &Diagnostics,
) -> Collected {
    let mut graph = Graph {
        resolver,
        diag,
        expanded: expanded_types,
        result: TypeCollectionResult::default(),
        names: HashMap::new(),
        requested: HashMap::new(),
        pending: Vec::new(),
    };
    for cmd in commands {
        for ty in cmd.types() {
            graph.visit(ty, &cmd.source_file, None);
        }
    }
    graph.finish()
}

struct Graph<'a> {
    resolver: &'a ModuleResolver,
    diag: &'a Diagnostics,
    expanded: Option<&'a ParsedTypes>,
    result: TypeCollectionResult,
    names: HashMap<String, (String, PathBuf)>,
    requested: HashMap<String, BTreeSet<String>>,
    pending: Vec<(String, Definition)>,
}

impl Graph<'_> {
    fn visit(&mut self, ty: &RustType, from: &Path, owner: Option<&str>) {
        let mut names = BTreeSet::new();
        ty.walk_while(&mut |ty| {
            let RustType::Custom { name, args } = ty else {
                return true;
            };
            if name == crate::known_types::SERIALIZED_RESULT
                || owner == Some(name)
                || (name == "Self" && owner.is_some())
            {
                return true;
            }
            names.insert(name.as_str());
            // An unresolved generic becomes unknown as a whole. Its argument
            // types cannot occur in either module solely through this use.
            args.is_empty() || matches!(self.resolver.lookup(name, from), Ok(Some(_)))
        });
        for name in names {
            self.enqueue(name, from, owner.is_none());
        }
    }

    fn register(&mut self, name: &str, key: &str, file: &Path) {
        if let Some((previous, source)) = self.names.get(name) {
            if previous != key || source != file {
                self.diag.error(format!(
                    "Type name conflict for '{name}': {previous} and {key}"
                ));
                let files = self
                    .result
                    .conflicts
                    .entry(name.into())
                    .or_insert_with(|| vec![source.clone()]);
                if source != file && !files.iter().any(|p| p == file) {
                    files.push(file.into());
                }
            }
            return;
        }
        self.names.insert(name.into(), (key.into(), file.into()));
    }

    fn enqueue(&mut self, path: &str, from: &Path, in_signature: bool) {
        let name = simple_name(path);
        let binding = match self.resolver.lookup(path, from) {
            Ok(Some(binding)) => binding,
            Err(files) => {
                self.result.conflicts.insert(name.into(), files);
                return;
            }
            Ok(None) => {
                self.result
                    .unresolved
                    .entry(path.into())
                    .or_insert_with(|| from.into());
                return;
            }
        };
        let first = !self.requested.contains_key(binding.key);
        let requests = self.requested.entry(binding.key.into()).or_default();
        if in_signature || name != simple_name(binding.key) {
            requests.insert(name.into());
        }
        if !first {
            return;
        }
        let def = binding
            .definition
            .cloned()
            .or_else(|| self.expanded?.definition(simple_name(binding.key)));
        if let Some(def) = def {
            self.pending.push((binding.key.into(), def));
        } else {
            self.result.unresolved.insert(path.into(), from.into());
        }
    }

    fn finish(mut self) -> Collected {
        let mut declarations = Vec::new();
        let mut counts = HashMap::<String, usize>::new();
        while let Some((key, def)) = self.pending.pop() {
            if let Some(info) = self.resolver.details.get(&key) {
                for default in info.defaults.values() {
                    self.visit(default, def.source(), Some(&key));
                }
            }
            match &def {
                Definition::Struct(s) => {
                    for field in &s.fields {
                        self.visit(&field.ty, &s.source_file, Some(&key));
                    }
                }
                Definition::Enum(e) => {
                    e.visit_types(|ty| self.visit(ty, &e.source_file, Some(&key)))
                }
                Definition::Alias(a) => self.visit(&a.target, &a.source_file, Some(&key)),
            }
            *counts.entry(def.name().to_owned()).or_default() += 1;
            declarations.push((key, def));
        }

        // An internal field can refer to a declaration by its original
        // name even when the public signature selected an explicit alias.
        for (key, def) in &declarations {
            let names = self.requested.get_mut(key).expect("queued binding");
            if names.is_empty() {
                names.insert(def.name().to_owned());
            }
            for name in names.clone() {
                self.register(&name, key, def.source());
            }
        }
        let mut renamed = HashMap::new();
        // Expose the original name when unique. If two structs are both
        // called User, distinct explicit imports can name each declaration.
        for (key, def) in &mut declarations {
            let names = &self.requested[key];
            let occupied = counts[def.name()] > 1
                || self
                    .names
                    .get(def.name())
                    .is_some_and(|(other, _)| other != key);
            if occupied && !names.contains(def.name()) {
                def.rename(
                    names
                        .first()
                        .expect("every reachable type has a name")
                        .clone(),
                );
                renamed.insert(key.clone(), def.name().to_owned());
            }
        }

        let mut info = HashMap::new();
        let mut reexports = BTreeMap::new();
        for (key, mut def) in declarations {
            let names = &self.requested[&key];
            def.bind_references(&key, &renamed);
            if let Some(details) = self.resolver.details.get(&key) {
                for msg in &details.warnings {
                    self.diag.warn(format!(
                        "{} ({}): {msg}",
                        def.name(),
                        def.source().display()
                    ));
                }
                info.insert(def.name().to_owned(), details.clone());
            }
            for name in names.iter().filter(|n| n.as_str() != def.name()) {
                if let Some(details) = self.resolver.details.get(&key) {
                    info.insert(
                        name.clone(),
                        ModelInfo {
                            defaults: details.defaults.clone(),
                            ..ModelInfo::default()
                        },
                    );
                }
                let generics = def.generics().to_vec();
                let args = generics.iter().cloned().map(RustType::Generic).collect();
                reexports.insert(
                    name.clone(),
                    RustTypeAlias {
                        name: name.clone(),
                        generics,
                        target: RustType::Custom {
                            name: def.name().to_owned(),
                            args,
                        },
                        source_file: def.source().into(),
                    },
                );
            }
            match def {
                Definition::Struct(s) => self.result.structs.push(s),
                Definition::Enum(e) => self.result.enums.push(e),
                Definition::Alias(a) => self.result.aliases.push(a),
            }
        }
        self.result.aliases.extend(reexports.into_values());
        Collected {
            models: self.result,
            info,
        }
    }
}

impl ParsedTypes {
    fn definition(&self, name: &str) -> Option<Definition> {
        self.structs
            .iter()
            .find(|s| s.name == name)
            .cloned()
            .map(Definition::Struct)
            .or_else(|| {
                self.enums
                    .iter()
                    .find(|e| e.name == name)
                    .cloned()
                    .map(Definition::Enum)
            })
            .or_else(|| {
                self.aliases
                    .iter()
                    .find(|a| a.name == name)
                    .cloned()
                    .map(Definition::Alias)
            })
    }
}
