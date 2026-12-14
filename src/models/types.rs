use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

use super::RustType;

/// Represents a parsed Rust struct
#[derive(Debug, Clone, PartialEq)]
pub struct RustStruct {
    /// Name of the struct
    pub name: String,
    /// Generic type parameters (e.g., ["T", "U"])
    pub generics: Vec<String>,
    /// Struct fields
    pub fields: Vec<StructField>,
    /// Serialization shape — how serde wires this struct onto the JSON output.
    /// Derived from the AST form and `#[serde(transparent)]`.
    pub shape: StructShape,
    /// Source file where the struct was found
    pub source_file: PathBuf,
}

/// How serde serializes this struct.
///
/// - `Named` — `struct Foo { a: T }` → `{ "a": T }`.
/// - `Newtype` — `struct Foo(T)` or a `#[serde(transparent)]` one-field
///   struct → `T` (no wrapper).
/// - `Tuple` — `struct Foo(T1, T2)` → `[T1, T2]`.
/// - `Unit` — `struct Foo;` → `null`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StructShape {
    #[default]
    Named,
    Newtype,
    Tuple,
    Unit,
}

/// Represents a struct field
#[derive(Debug, Clone, PartialEq)]
pub struct StructField {
    /// Field name as it appears in serialized output.
    /// Already reflects serde `rename`/`rename_all` transformations applied by the parser.
    pub name: String,
    /// Field type
    pub ty: RustType,
    /// Whether the name came from a serde `rename` or `rename_all` attribute.
    /// Informational only — `name` is always authoritative for TypeScript output.
    pub has_explicit_rename: bool,
    /// An optional key consumes one outer Option, when present.
    /// A nested Option keeps the value nullable even if the key may be omitted.
    pub use_optional: bool,
    /// Whether the field is flattened via #[serde(flatten)]
    /// If true, the field's type will be intersected with the parent type in TypeScript
    pub is_flatten: bool,
}

/// Represents a parsed Rust enum
#[derive(Debug, Clone, PartialEq)]
pub struct RustEnum {
    /// Name of the enum
    pub name: String,
    /// Generic type parameters (e.g., ["T", "U"])
    pub generics: Vec<String>,
    /// Enum variants
    pub variants: Vec<EnumVariant>,
    /// Source file where the enum was found
    pub source_file: PathBuf,
    /// Serde representation of the enum (External, Internal, Adjacent, Untagged)
    pub representation: EnumRepresentation,
}

/// Represents a parsed Rust type alias
#[derive(Debug, Clone, PartialEq)]
pub struct RustTypeAlias {
    /// Name of the alias
    pub name: String,
    /// Generic type parameters (e.g., ["T", "U"])
    pub generics: Vec<String>,
    /// Alias target type
    pub target: RustType,
    /// Source file where the alias was found
    pub source_file: PathBuf,
}

/// Represents the serde representation of an enum
#[derive(Debug, Clone, PartialEq, Default)]
pub enum EnumRepresentation {
    /// default: { "Variant": { ... } }
    #[default]
    External,
    /// #[serde(tag = "type")] -> { "type": "Variant", ... }
    Internal { tag: String },
    /// #[serde(tag = "t", content = "c")] -> { "t": "Variant", "c": { ... } }
    Adjacent { tag: String, content: String },
    /// #[serde(untagged)] -> { ... }
    Untagged,
}

/// Represents an enum variant
#[derive(Debug, Clone, PartialEq)]
pub struct EnumVariant {
    /// Variant name as it appears in serialized output.
    /// Already reflects serde `rename`/`rename_all` transformations applied by the parser.
    pub name: String,
    /// Variant data (for tuple/struct variants)
    pub data: VariantData,
    /// Whether the name came from a serde `rename` or `rename_all` attribute.
    /// Informational only — `name` is always authoritative for TypeScript output.
    pub has_explicit_rename: bool,
}

/// Represents the data associated with an enum variant
#[derive(Debug, Clone, PartialEq)]
pub enum VariantData {
    /// Unit variant (no data)
    Unit,
    /// Tuple variant with types
    Tuple(Vec<RustType>),
    /// Struct variant with named fields
    Struct(Vec<StructField>),
}

impl RustEnum {
    pub(crate) fn visit_types(&self, mut visit: impl FnMut(&RustType)) {
        for variant in &self.variants {
            match &variant.data {
                VariantData::Unit => {}
                VariantData::Tuple(types) => types.iter().for_each(&mut visit),
                VariantData::Struct(fields) => fields.iter().for_each(|field| visit(&field.ty)),
            }
        }
    }
}

impl RustTypeAlias {
    /// Follow the outer type only. Nested type arguments stay intact and
    /// are substituted at each hop before looking up the next alias.
    pub(crate) fn expand<'a>(
        ty: &RustType,
        mut lookup: impl FnMut(&str) -> Option<(&'a str, &'a Self, &'a BTreeMap<String, RustType>)>,
    ) -> Option<RustType> {
        let mut current = Cow::Borrowed(ty);
        let mut seen = HashSet::new();
        while let RustType::Custom { name, args } = current.as_ref() {
            let Some((key, alias, defaults)) = lookup(name) else {
                break;
            };
            if !seen.insert(key) {
                return None;
            }
            current = Cow::Owned(alias.instantiate(args, defaults));
        }
        match current {
            Cow::Owned(value) => Some(value),
            Cow::Borrowed(_) => None,
        }
    }

    fn instantiate(&self, args: &[RustType], defaults: &BTreeMap<String, RustType>) -> RustType {
        let mut bindings = HashMap::<&str, RustType>::new();
        for (i, name) in self.generics.iter().enumerate() {
            if let Some(arg) = args.get(i) {
                bindings.insert(name, arg.clone());
            } else if let Some(default) = defaults.get(name) {
                let mut ty = default.clone();
                substitute(&mut ty, &bindings);
                bindings.insert(name, ty);
            }
        }
        let mut target = self.target.clone();
        substitute(&mut target, &bindings);
        target
    }
}

fn substitute(ty: &mut RustType, bindings: &HashMap<&str, RustType>) {
    ty.rewrite(&mut |ty| {
        if let RustType::Generic(param) = ty {
            if let Some(arg) = bindings.get(param.as_str()) {
                *ty = arg.clone();
            }
        }
    });
}
