//! Follow the type graph from command signatures. A Rust declaration is
//! identified by its module path, while TypeScript has one flat namespace.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use crate::diagnostics::Diagnostics;
use crate::models::{
    walk_custom_type_names, RustEnum, RustStruct, RustType, RustTypeAlias, TauriCommand,
    VariantData,
};
use crate::parser::{type_parser::Definition, ParsedTypes};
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
    let mut graph = Graph {
        resolver,
        diag,
        expanded: expanded_types,
        result: TypeCollectionResult::default(),
        names: HashMap::new(),
        reexports: BTreeMap::new(),
        pending: Vec::new(),
    };
    for cmd in commands {
        for ty in cmd.args.iter().map(|arg| &arg.ty).chain(&cmd.return_type) {
            graph.visit(ty, &cmd.source_file);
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
    reexports: BTreeMap<String, RustTypeAlias>,
    pending: Vec<Definition>,
}

impl Graph<'_> {
    fn visit(&mut self, ty: &RustType, from: &Path) {
        let mut names = BTreeSet::new();
        walk_custom_type_names(ty, &mut |name| {
            names.insert(name);
        });
        for name in names {
            self.enqueue(name, from);
        }
    }

    fn register(&mut self, name: &str, key: &str, file: &Path) -> bool {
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
            return false;
        }
        self.names.insert(name.into(), (key.into(), file.into()));
        true
    }

    fn enqueue(&mut self, path: &str, from: &Path) {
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
                    .entry(name.into())
                    .or_insert_with(|| from.into());
                return;
            }
        };
        let original = simple_name(binding.key);
        let first_use = self.register(original, binding.key, binding.file);
        let alias = original != name && self.register(name, binding.key, binding.file);
        if !first_use && !alias {
            return;
        }
        let expanded;
        let def = if let Some(def) = binding.definition {
            def
        } else if let Some(def) = self.expanded.and_then(|p| p.definition(original)) {
            expanded = def;
            &expanded
        } else {
            self.result.unresolved.insert(name.into(), from.into());
            return;
        };
        if alias {
            let generics = def.generics().to_vec();
            let args = generics.iter().cloned().map(RustType::Generic).collect();
            self.reexports.insert(
                name.into(),
                RustTypeAlias {
                    name: name.into(),
                    generics,
                    target: RustType::Custom {
                        name: original.into(),
                        args,
                    },
                    source_file: binding.file.into(),
                },
            );
        }
        if first_use {
            self.pending.push(def.clone());
        }
    }

    fn finish(mut self) -> TypeCollectionResult {
        while let Some(def) = self.pending.pop() {
            match def {
                Definition::Struct(s) => {
                    for field in &s.fields {
                        self.visit(&field.ty, &s.source_file);
                    }
                    self.result.structs.push(s);
                }
                Definition::Enum(e) => {
                    for variant in &e.variants {
                        match &variant.data {
                            VariantData::Struct(fields) => {
                                for field in fields {
                                    self.visit(&field.ty, &e.source_file);
                                }
                            }
                            VariantData::Tuple(types) => {
                                for ty in types {
                                    self.visit(ty, &e.source_file);
                                }
                            }
                            VariantData::Unit => {}
                        }
                    }
                    self.result.enums.push(e);
                }
                Definition::Alias(a) => {
                    self.visit(&a.target, &a.source_file);
                    self.result.aliases.push(a);
                }
            }
        }
        self.result.aliases.extend(self.reexports.into_values());
        self.result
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
