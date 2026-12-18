mod expanded;
mod serde_attrs;

use anyhow::Result;
use std::collections::HashSet;
use std::path::Path;
use syn::{ext::IdentExt, Fields, Item, ItemEnum, ItemStruct};

use crate::models::{
    EnumRepresentation, EnumVariant, RustEnum, RustStruct, RustTypeAlias, StructField, VariantData,
};

use super::type_extractor::parse_in_scope;
use crate::models::StructShape;
use crate::resolver::{ModuleResolver, TypeScope};
use expanded::collect_serializable_types;
use serde_attrs::{rename_field, rename_variant, Attrs};

/// Parsed types from a Rust file.
#[derive(Debug, Default, Clone)]
pub struct ParsedTypes {
    pub structs: Vec<RustStruct>,
    pub enums: Vec<RustEnum>,
    pub aliases: Vec<RustTypeAlias>,
}

/// Switches that control the discovery strategy.
///
/// Two orthogonal choices collapse into four presets:
///
/// * **Where the input came from** — a plain Rust source file (where
///   `#[derive(Serialize)]` is still an attribute text) versus the
///   output of `cargo expand` (where the derive has already been
///   replaced by an explicit `impl Serialize for Foo` block).
/// * **Whether to filter to types that carry a serde derive** — the
///   pipeline collects everything it can reach so the resolver has a
///   complete view; tests usually want filtering on so they can
///   exercise it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ParseOptions {
    /// Input is `cargo expand` output rather than raw source.
    pub expanded: bool,
    /// Include every struct/enum/alias, not just ones with serde derives.
    pub include_all: bool,
}

impl ParseOptions {
    /// Source file, only types with `#[derive(Serialize)]` / `Deserialize`.
    /// The typical "show me what the user wrote" mode.
    pub const SOURCE: Self = Self {
        expanded: false,
        include_all: false,
    };
    /// Source file, every struct/enum/alias regardless of serde attrs.
    /// Used by the reachable-type walker — if a command signature
    /// names a type, we want its definition even without a derive.
    pub const SOURCE_ALL: Self = Self {
        expanded: false,
        include_all: true,
    };
    /// `cargo expand` output, only types with a serde impl.
    pub const EXPANDED: Self = Self {
        expanded: true,
        include_all: false,
    };
    /// `cargo expand` output, every type. Used by the pipeline to
    /// register macro-generated types that aren't visible in source.
    pub const EXPANDED_ALL: Self = Self {
        expanded: true,
        include_all: true,
    };
}

/// Parse a Rust source buffer and return the types it defines.
///
/// Replaces the previous four `parse_types*` wrappers (`parse_types`,
/// `parse_types_with_aliases`, `parse_types_expanded`,
/// `parse_types_expanded_with_aliases`) — the distinctions now live in
/// `ParseOptions`. Destructure `ParsedTypes` when you only care about a
/// subset of the output:
/// `let ParsedTypes { structs, .. } = parse_types(code, path, ParseOptions::SOURCE)?;`
pub fn parse_types(
    content: &str,
    source_file: &Path,
    options: ParseOptions,
) -> Result<ParsedTypes> {
    let syntax = syn::parse_file(content)?;
    let resolver = ModuleResolver::for_items(&syntax.items);
    Ok(types_in_scope(
        &syntax.items,
        source_file,
        options,
        &resolver,
    ))
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct ModelInfo {
    pub include: bool,
    pub warnings: Vec<String>,
    pub defaults: std::collections::BTreeMap<String, crate::models::RustType>,
    pub tag: Option<(String, String)>,
    pub rust_alias_target: Option<String>,
    pub untagged: HashSet<usize>,
    pub tuple_options: std::collections::HashMap<usize, Vec<bool>>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Definition {
    Struct(RustStruct),
    Enum(RustEnum),
    Alias(RustTypeAlias),
}

impl Definition {
    pub(crate) fn name(&self) -> &str {
        match self {
            Self::Struct(s) => &s.name,
            Self::Enum(e) => &e.name,
            Self::Alias(a) => &a.name,
        }
    }

    pub(crate) fn bind_references(
        &mut self,
        key: &str,
        renamed: &std::collections::HashMap<String, String>,
        info: &mut ModelInfo,
    ) {
        use crate::models::RustType;
        let name = self.name().to_owned();
        let generics = self.generics().to_owned();
        let mut bind = |ty: &mut RustType| {
            if let RustType::Custom { name: path, args } = ty {
                if path == "Self" {
                    *args = generics.iter().cloned().map(RustType::Generic).collect();
                    path.clone_from(&name);
                } else if let Some(export) = renamed.get(path) {
                    path.clone_from(export);
                } else if path == key {
                    path.clone_from(&name);
                }
            }
        };
        for default in info.defaults.values_mut() {
            default.rewrite(&mut bind);
        }
        match self {
            Self::Struct(s) => s.fields.iter_mut().for_each(|f| f.ty.rewrite(&mut bind)),
            Self::Enum(e) => {
                for variant in &mut e.variants {
                    match &mut variant.data {
                        VariantData::Tuple(items) => {
                            items.iter_mut().for_each(|ty| ty.rewrite(&mut bind))
                        }
                        VariantData::Struct(fields) => {
                            fields.iter_mut().for_each(|f| f.ty.rewrite(&mut bind))
                        }
                        VariantData::Unit => {}
                    }
                }
            }
            Self::Alias(a) => a.target.rewrite(&mut bind),
        }
    }

    pub(crate) fn rename(&mut self, name: String) {
        match self {
            Self::Struct(s) => s.name = name,
            Self::Enum(e) => e.name = name,
            Self::Alias(a) => a.name = name,
        }
    }

    pub(crate) fn generics(&self) -> &[String] {
        match self {
            Self::Struct(s) => &s.generics,
            Self::Enum(e) => &e.generics,
            Self::Alias(a) => &a.generics,
        }
    }

    pub(crate) fn source(&self) -> &Path {
        match self {
            Self::Struct(s) => &s.source_file,
            Self::Enum(e) => &e.source_file,
            Self::Alias(a) => &a.source_file,
        }
    }

    pub(crate) fn set_source(&mut self, source: &Path) {
        match self {
            Self::Struct(s) => s.source_file = source.to_owned(),
            Self::Enum(e) => e.source_file = source.to_owned(),
            Self::Alias(a) => a.source_file = source.to_owned(),
        }
    }
}

pub(crate) fn types_in_scope(
    items: &[Item],
    source_file: &Path,
    options: ParseOptions,
    resolver: &ModuleResolver,
) -> ParsedTypes {
    let mut parsed = ParsedTypes::default();
    visit_definitions(
        items,
        source_file,
        options,
        &resolver.type_scope(source_file),
        |_, def, info| {
            for msg in info.warnings {
                crate::diagnostics::warn(format!("{}: {msg}", def.name()));
            }
            match def {
                Definition::Struct(s) => parsed.structs.push(s),
                Definition::Enum(e) => parsed.enums.push(e),
                Definition::Alias(a) => parsed.aliases.push(a),
            }
        },
    );
    parsed
}

pub(crate) fn visit_definitions(
    items: &[Item],
    source_file: &Path,
    options: ParseOptions,
    scope: &TypeScope<'_>,
    mut visit: impl FnMut(&str, Definition, ModelInfo),
) {
    let serializable = if options.expanded && !options.include_all {
        collect_serializable_types(items)
    } else {
        HashSet::new()
    };
    parse_items(
        items,
        source_file,
        options,
        &serializable,
        scope,
        &mut visit,
    );
}

fn parse_items(
    items: &[Item],
    source_file: &Path,
    options: ParseOptions,
    serializable: &HashSet<String>,
    scope: &TypeScope<'_>,
    visit: &mut impl FnMut(&str, Definition, ModelInfo),
) {
    let include = |ident: &syn::Ident, attrs: &[syn::Attribute]| {
        options.include_all
            || is_serializable(attrs)
            || (options.expanded && serializable.contains(&ident.to_string()))
    };
    for item in items {
        let mut info = ModelInfo::default();
        let def = match item {
            Item::Struct(s)
                if include(&s.ident, &s.attrs)
                    || (options.expanded && has_serde_field_attrs(s)) =>
            {
                Definition::Struct(parse_struct(s, source_file, scope, &mut info))
            }
            Item::Enum(e)
                if include(&e.ident, &e.attrs)
                    || (options.expanded && has_serde_variant_attrs(e)) =>
            {
                Definition::Enum(parse_enum(e, source_file, scope, &mut info))
            }
            Item::Type(t) => Definition::Alias(parse_alias(t, source_file, scope, &mut info)),
            Item::Mod(m) => {
                if let Some((_, inner)) = &m.content {
                    parse_items(
                        inner,
                        source_file,
                        options,
                        serializable,
                        &scope.child(&m.ident),
                        visit,
                    );
                }
                continue;
            }
            _ => continue,
        };
        visit(&scope.module, def, info);
    }
}

fn generics(
    params: &syn::Generics,
    scope: &TypeScope<'_>,
    info: &mut ModelInfo,
) -> (Vec<String>, HashSet<String>) {
    let names: Vec<_> = params
        .type_params()
        .map(|p| crate::utils::rust_name(&p.ident))
        .collect();
    let lookup = names.iter().cloned().collect();
    for param in params.type_params() {
        if let Some(default) = &param.default {
            info.defaults.insert(
                crate::utils::rust_name(&param.ident),
                parse_in_scope(default, &lookup, scope),
            );
        }
    }
    (names, lookup)
}

fn parse_alias(
    item: &syn::ItemType,
    source: &Path,
    scope: &TypeScope<'_>,
    info: &mut ModelInfo,
) -> RustTypeAlias {
    let (generics, params) = generics(&item.generics, scope, info);
    // Preserve the declared Rust target for resolve_alias_target. The wire
    // representation erases wrappers and merges collection implementations.
    let mut target = item.ty.as_ref();
    while let syn::Type::Reference(reference) = target {
        target = &reference.elem;
    }
    if let syn::Type::Path(path) = target {
        info.rust_alias_target = scope.resolve(&path.path);
    }
    RustTypeAlias {
        name: crate::utils::rust_name(&item.ident),
        generics,
        target: parse_in_scope(&item.ty, &params, scope),
        source_file: source.to_owned(),
    }
}

fn is_serializable(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path().is_ident("derive")
            && attr
                .parse_args_with(
                    syn::punctuated::Punctuated::<syn::Path, syn::Token![,]>::parse_terminated,
                )
                .is_ok_and(|paths| {
                    paths.iter().any(|path| {
                        path.segments.last().is_some_and(|seg| {
                            seg.ident == "Serialize" || seg.ident == "Deserialize"
                        })
                    })
                })
    })
}

fn has_serde(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| attr.path().is_ident("serde"))
}

fn has_serde_field_attrs(item: &ItemStruct) -> bool {
    item.fields.iter().any(|field| has_serde(&field.attrs))
}

fn has_serde_variant_attrs(item: &ItemEnum) -> bool {
    item.variants.iter().any(|variant| {
        has_serde(&variant.attrs) || variant.fields.iter().any(|field| has_serde(&field.attrs))
    })
}

fn parse_fields(
    fields: &Fields,
    rule: Option<&str>,
    container: Option<&Attrs>,
    params: &HashSet<String>,
    scope: &TypeScope<'_>,
    info: &mut ModelInfo,
) -> Vec<StructField> {
    let newtype = matches!(fields, Fields::Unnamed(t) if t.unnamed.len() == 1);
    let default = container.is_some_and(|c| c.default);
    fields
        .iter()
        .enumerate()
        .filter_map(|(index, field)| {
            let mut attrs = Attrs::parse(&field.attrs);
            attrs.resolve_adapter(scope);
            // Serde always serializes the inner value of a newtype struct.
            // A skipped field in a newtype *variant* turns it into a unit.
            if attrs.skip && !(newtype && container.is_some()) {
                return None;
            }
            let ty = parse_in_scope(&field.ty, params, scope);
            if container.is_some_and(|c| c.transparent)
                && matches!(&ty, crate::models::RustType::Primitive(name) if name == "PhantomData")
            {
                return None;
            }
            let Some(ident) = &field.ident else {
                let name = index.to_string();
                let (ty, use_optional) = if newtype {
                    (attrs.wire_type(ty), false)
                } else {
                    attrs.field_type(ty, default, &name, &mut info.warnings)
                };
                return Some(StructField {
                    name,
                    ty,
                    has_explicit_rename: false,
                    use_optional,
                    is_flatten: false,
                });
            };
            let raw = ident.unraw().to_string();
            let (ty, use_optional) = attrs.field_type(ty, default, &raw, &mut info.warnings);
            let renamed = attrs.rename.or_else(|| rename_field(&raw, rule));
            Some(StructField {
                has_explicit_rename: renamed.is_some(),
                name: renamed.unwrap_or(raw),
                ty,
                use_optional,
                is_flatten: attrs.flatten,
            })
        })
        .collect()
}

fn parse_struct(
    item: &ItemStruct,
    source: &Path,
    scope: &TypeScope<'_>,
    info: &mut ModelInfo,
) -> RustStruct {
    let (generics, params) = generics(&item.generics, scope, info);
    let attrs = Attrs::parse(&item.attrs);
    info.include = attrs.include;
    if let Some(tag) = &attrs.tag {
        let value = attrs
            .rename
            .clone()
            .unwrap_or_else(|| crate::utils::rust_name(&item.ident));
        info.tag = Some((tag.clone(), value));
    }
    let fields = parse_fields(
        &item.fields,
        attrs.rename_all.as_deref(),
        Some(&attrs),
        &params,
        scope,
        info,
    );
    let shape = match &item.fields {
        _ if attrs.transparent && fields.len() == 1 => StructShape::Newtype,
        Fields::Named(_) => StructShape::Named,
        Fields::Unnamed(f) if f.unnamed.len() == 1 && fields.len() == 1 => StructShape::Newtype,
        Fields::Unnamed(_) => StructShape::Tuple,
        Fields::Unit => StructShape::Unit,
    };
    RustStruct {
        name: crate::utils::rust_name(&item.ident),
        generics,
        fields,
        shape,
        source_file: source.to_owned(),
    }
}

fn parse_enum(
    item: &ItemEnum,
    source: &Path,
    scope: &TypeScope<'_>,
    info: &mut ModelInfo,
) -> RustEnum {
    let (generics, params) = generics(&item.generics, scope, info);
    let attrs = Attrs::parse(&item.attrs);
    info.include = attrs.include;
    let representation = match (attrs.untagged, attrs.tag, attrs.content) {
        (true, _, _) => EnumRepresentation::Untagged,
        (_, Some(tag), Some(content)) => EnumRepresentation::Adjacent { tag, content },
        (_, Some(tag), None) => EnumRepresentation::Internal { tag },
        _ => EnumRepresentation::External,
    };
    let mut index = 0;
    let variants = item
        .variants
        .iter()
        .filter_map(|variant| {
            let local = Attrs::parse(&variant.attrs);
            if local.skip {
                return None;
            }
            if local.untagged {
                info.untagged.insert(index);
            }
            index += 1;
            let raw = variant.ident.unraw().to_string();
            let renamed = local
                .rename
                .or_else(|| rename_variant(&raw, attrs.rename_all.as_deref()));
            let rule = local
                .rename_all
                .as_deref()
                .or(attrs.rename_all_fields.as_deref());
            let data = match &variant.fields {
                Fields::Unit => VariantData::Unit,
                Fields::Unnamed(unnamed) => {
                    let fields = parse_fields(&variant.fields, None, None, &params, scope, info);
                    let is_tuple = unnamed.unnamed.len() > 1;
                    let conditional = is_tuple && fields.iter().any(|f| f.use_optional);
                    if conditional {
                        info.tuple_options
                            .insert(index - 1, fields.iter().map(|f| f.use_optional).collect());
                    }
                    let types: Vec<_> = fields.into_iter().map(|f| f.ty).collect();
                    if unnamed.unnamed.len() == 1 && types.is_empty() {
                        VariantData::Unit
                    } else if is_tuple && !conditional && types.len() == 1 {
                        VariantData::Tuple(vec![crate::models::RustType::Tuple(types)])
                    } else {
                        VariantData::Tuple(types)
                    }
                }
                Fields::Named(_) => VariantData::Struct(parse_fields(
                    &variant.fields,
                    rule,
                    None,
                    &params,
                    scope,
                    info,
                )),
            };
            Some(EnumVariant {
                has_explicit_rename: renamed.is_some(),
                name: renamed.unwrap_or(raw),
                data,
            })
        })
        .collect();
    RustEnum {
        name: crate::utils::rust_name(&item.ident),
        generics,
        variants,
        source_file: source.to_owned(),
        representation,
    }
}

#[cfg(test)]
mod tests;
