use crate::known_types::{
    is_external_number_type, is_primitive_type, BYTES_TYPE, EXTERNAL_STRING_TYPES,
    JIFF_STRING_TYPES, JSON_VALUE_TYPE,
};
use crate::models::RustType;
use crate::resolver::{ModuleResolver, TypeScope};
use std::collections::HashSet;
use syn::{GenericArgument, PathArguments, Type};

/// Parse a Rust type into our RustType representation (without generic context)
pub fn parse_type(ty: &Type) -> RustType {
    parse_type_with_context(ty, &HashSet::new())
}

/// Parse a Rust type with known generic parameters from the parent struct/enum
pub fn parse_type_with_context(ty: &Type, generic_params: &HashSet<String>) -> RustType {
    let parsed = parse_in_scope(ty, generic_params, &ModuleResolver::new().root_scope());
    parsed.as_command_result().unwrap_or(parsed)
}

pub(super) fn parse_in_scope(
    ty: &Type,
    generic_params: &HashSet<String>,
    scope: &TypeScope<'_>,
) -> RustType {
    let parse = |ty: &Type| parse_in_scope(ty, generic_params, scope);
    match ty {
        Type::Path(ty) => {
            let Some(segment) = ty.path.segments.last() else {
                return RustType::Unknown("unknown path".into());
            };
            if ty.path.is_ident("Self") {
                return RustType::custom("Self");
            }
            let ident = crate::utils::rust_name(&segment.ident);
            if ty.path.get_ident().is_some() && generic_params.contains(&ident) {
                return RustType::Generic(ident);
            }

            let origin = scope.resolve(&ty.path);
            let resolved = origin.as_deref().unwrap_or(&ident);
            let name = crate::utils::simple_name(resolved);
            let mut args = type_args(&segment.arguments).map(parse);
            let custom = |args| RustType::Custom {
                name: scope.reference(&ty.path, resolved),
                args,
            };
            // Lexically visible declarations win over name-only compatibility
            // mappings such as Value, Channel, Duration and even String.
            if !crate::known_types::known_origin(resolved) {
                return custom(args.collect());
            }
            if resolved.starts_with("tauri::") && crate::known_types::injected(resolved) {
                return RustType::custom(resolved);
            }
            if matches!(resolved, "std::time::Duration" | "core::time::Duration") {
                return RustType::Primitive("std::time::Duration".into());
            }
            if matches!(name, "str" | "char") {
                return RustType::Primitive("String".into());
            }
            if is_primitive_type(name)
                || JIFF_STRING_TYPES.contains(&resolved)
                || EXTERNAL_STRING_TYPES.contains(&name)
                || is_external_number_type(name)
                || name == JSON_VALUE_TYPE
                || name == BYTES_TYPE
            {
                return RustType::Primitive(name.to_owned());
            }

            let missing = || RustType::Unknown(format!("{name}<?>"));
            match name {
                "Vec" | "VecDeque" | "HashSet" | "BTreeSet" => args
                    .next()
                    .map_or_else(missing, |ty| RustType::Vec(Box::new(ty))),
                "Option" => args
                    .next()
                    .map_or_else(missing, |ty| RustType::Option(Box::new(ty))),
                "Result" => match (args.next(), args.next()) {
                    (Some(ok), Some(err)) => RustType::Custom {
                        name: crate::known_types::SERIALIZED_RESULT.into(),
                        args: vec![ok, err],
                    },
                    (Some(ok), None) => RustType::Result(Box::new(ok)),
                    _ => missing(),
                },
                "Channel" => RustType::Channel(Box::new(
                    args.next()
                        .unwrap_or_else(|| RustType::Primitive(JSON_VALUE_TYPE.into())),
                )),
                "PhantomData" => RustType::Primitive("PhantomData".into()),
                "HashMap" | "BTreeMap" => match (args.next(), args.next()) {
                    (Some(key), Some(value)) => RustType::HashMap {
                        key: Box::new(key),
                        value: Box::new(value),
                    },
                    _ => RustType::Unknown(format!("{name}<?, ?>")),
                },
                "Box" | "Rc" | "Arc" | "Cow" => args.next().unwrap_or_else(missing),
                _ => custom(args.collect()),
            }
        }
        Type::Tuple(tuple) if tuple.elems.is_empty() => RustType::Unit,
        Type::Tuple(tuple) => RustType::Tuple(tuple.elems.iter().map(parse).collect()),
        Type::Reference(reference) => parse(&reference.elem),
        Type::Paren(paren) => parse(&paren.elem),
        Type::Group(group) => parse(&group.elem),
        Type::Slice(slice) => RustType::Vec(Box::new(parse(&slice.elem))),
        Type::Array(array) => RustType::Vec(Box::new(parse(&array.elem))),
        Type::TraitObject(_) => RustType::Unknown("dyn Trait".into()),
        Type::ImplTrait(_) => RustType::Unknown("impl Trait".into()),
        Type::BareFn(_) => RustType::Unknown("fn pointer".into()),
        Type::Ptr(_) => RustType::Unknown("raw pointer".into()),
        Type::Macro(_) => RustType::Unknown("type macro".into()),
        Type::Never(_) => RustType::Unknown("never".into()),
        Type::Infer(_) => RustType::Unknown("inferred type".into()),
        _ => RustType::Unknown("unsupported type".into()),
    }
}

// A lifetime may precede the first type, e.g. Cow<'a, str>.
fn type_args(args: &PathArguments) -> impl Iterator<Item = &Type> {
    let angle = match args {
        PathArguments::AngleBracketed(args) => Some(&args.args),
        _ => None,
    };
    angle.into_iter().flatten().filter_map(|arg| match arg {
        GenericArgument::Type(ty) => Some(ty),
        _ => None,
    })
}

#[cfg(test)]
mod tests;
