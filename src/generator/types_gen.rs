use crate::models::{
    EnumRepresentation, EnumVariant, RustEnum, RustStruct, RustType, RustTypeAlias, StructField,
    StructShape, VariantData,
};

use super::{
    names::{literal, property},
    type_mapper::{dictionary, rust_to_typescript},
    GeneratorContext, HEADER,
};

/// Generate the TypeScript declarations for all reachable models.
pub fn generate_types_file(
    structs: &[RustStruct],
    enums: &[RustEnum],
    aliases: &[RustTypeAlias],
    ctx: &GeneratorContext,
) -> String {
    let mut output = String::from(HEADER);
    let mut channel = ctx.channel_in_alias
        || ctx
            .info
            .values()
            .any(|model| model.defaults.values().any(|ty| ctx.uses_channel(ty)))
        || structs
            .iter()
            .flat_map(|s| &s.fields)
            .any(|f| ctx.uses_channel(&f.ty))
        || aliases.iter().any(|a| ctx.uses_channel(&a.target));
    for e in enums {
        if channel {
            break;
        }
        e.visit_types(|ty| channel |= ctx.uses_channel(ty));
    }
    if channel {
        output.push_str(&format!(
            "import type {{ {} }} from \"@tauri-apps/api/core\";\n\n",
            ctx.channel_import()
        ));
    }

    for s in structs {
        output.push_str(&generate_interface(s, ctx));
        output.push('\n');
    }
    for e in enums {
        output.push_str(&generate_enum_type(e, ctx));
        output.push('\n');
    }
    for alias in aliases {
        let name = declaration(&alias.name, &alias.generics, ctx);
        let target = rust_to_typescript(&alias.target, ctx);
        output.push_str(&format!("export type {name} = {target};\n\n"));
    }
    output
}

fn declaration(name: &str, generics: &[String], ctx: &GeneratorContext) -> String {
    let model = ctx.info.get(name);
    let name = ctx.format_type_name(name);
    if generics.is_empty() {
        return name;
    }
    let params: Vec<_> = generics
        .iter()
        .map(|p| {
            let param = ctx.generic_name(p);
            match model.and_then(|info| info.defaults.get(p)) {
                Some(ty) => format!("{param} = {}", rust_to_typescript(ty, ctx)),
                None => param,
            }
        })
        .collect();
    format!("{name}<{}>", params.join(", "))
}

fn element(ty: &RustType, optional: bool, ctx: &GeneratorContext) -> (String, bool) {
    if optional {
        match ty {
            RustType::Option(inner) => return (rust_to_typescript(inner, ctx), true),
            RustType::Custom { name, .. } => {
                if let Some(RustType::Option(inner)) = ctx.expand_alias(ty) {
                    return (rust_to_typescript(&inner, ctx), true);
                }
                crate::diagnostics::warn(format!(
                    "Expected Option<T> for optional field of type '{name}', ignoring"
                ));
                return (rust_to_typescript(ty, ctx), false);
            }
            _ => {}
        }
    }
    (rust_to_typescript(ty, ctx), optional)
}

fn string_map<'a>(ty: &'a RustType, ctx: &GeneratorContext) -> Option<&'a RustType> {
    let RustType::HashMap { key, value } = ty else {
        return None;
    };
    let resolved = ctx.expand_alias(key);
    let key = resolved.as_ref().unwrap_or(key);
    (rust_to_typescript(key, ctx) == "string").then_some(value.as_ref())
}

fn object(
    fields: &[StructField],
    tag: Option<String>,
    multiline: bool,
    ctx: &GeneratorContext,
) -> String {
    let mut props: Vec<_> = tag.into_iter().collect();
    let mut fixed = Vec::new();
    if !props.is_empty() {
        fixed.push("string".to_owned());
    }
    let mut maps = Vec::new();
    let mut inline = false;
    let mut parts = Vec::new();
    for field in fields {
        if !field.is_flatten {
            inline |= ctx.references_alias(&field.ty);
            let (value, optional) = element(&field.ty, field.use_optional, ctx);
            let marker = if optional { "?" } else { "" };
            props.push(format!("{}{marker}: {value}", property(&field.name)));
            fixed.push(value);
            if optional {
                fixed.push("undefined".into());
            }
            continue;
        }
        let outer = ctx.expand_alias(&field.ty);
        let (ty, partial) = match outer.as_ref().unwrap_or(&field.ty) {
            RustType::Option(inner) => (inner.as_ref(), true),
            other => (other, field.use_optional),
        };
        let inner = ctx.expand_alias(ty);
        let ty = inner.as_ref().unwrap_or(ty);
        if let Some(value) = string_map(ty, ctx) {
            inline |= ctx.references_alias(value);
            maps.push(rust_to_typescript(value, ctx));
            continue;
        }
        inline |= ctx.references_alias(ty);
        if let RustType::Custom { name, .. } = ty {
            let simple = crate::utils::simple_name(name);
            if ctx.declaration(name) == Some(super::Declaration::Enum) {
                crate::diagnostics::warn(format!(
                    "#[serde(flatten)] on field '{}' targets enum '{simple}'. Only variants that serialize as a map can be flattened.",
                    field.name
                ));
            }
        }
        let value = rust_to_typescript(ty, ctx);
        parts.push(if partial {
            format!("{}<{value}>", ctx.builtin("Partial"))
        } else {
            value
        });
    }
    // TypeScript's string index signature also covers the non-flattened
    // fields. Include their types so valid payloads such as { id: 1 } work.
    if !maps.is_empty() {
        for part in &parts {
            fixed.push(format!("({part})[keyof ({part})]"));
        }
        for member in fixed {
            if !maps.contains(&member) {
                maps.push(member);
            }
        }
        parts.push(dictionary(None, &maps.join(" | "), inline, ctx));
    }
    if !props.is_empty() || parts.is_empty() {
        let body = if multiline {
            let mut body = String::from("{\n");
            for prop in props {
                body.push_str(&format!("  {prop};\n"));
            }
            body.push('}');
            body
        } else {
            format!("{{ {} }}", props.join("; "))
        };
        parts.insert(0, body);
    }
    parts.join(" & ")
}

fn tuple<'a>(types: impl Iterator<Item = (&'a RustType, bool)>, ctx: &GeneratorContext) -> String {
    // A missing element shifts every following position. A tuple spread
    // can also represent omissions before a required element.
    let fields: Vec<_> = types
        .map(|(ty, optional)| {
            let (value, optional) = element(ty, optional, ctx);
            if optional {
                format!("...([] | [{value}])")
            } else {
                value
            }
        })
        .collect();
    format!("[{}]", fields.join(", "))
}

fn generate_interface(s: &RustStruct, ctx: &GeneratorContext) -> String {
    let name = declaration(&s.name, &s.generics, ctx);
    let body = match s.shape {
        StructShape::Unit => "null".into(),
        StructShape::Newtype if s.fields.len() == 1 => rust_to_typescript(&s.fields[0].ty, ctx),
        StructShape::Tuple => tuple(s.fields.iter().map(|f| (&f.ty, f.use_optional)), ctx),
        _ => {
            let tag = ctx
                .info
                .get(&s.name)
                .and_then(|info| info.tag.as_ref())
                .map(|(key, value)| format!("{}: {}", property(key), literal(value)));
            let body = object(&s.fields, tag, true, ctx);
            if !s.fields.iter().any(|f| f.is_flatten) {
                return format!("export interface {name} {body}\n");
            }
            body
        }
    };
    format!("export type {name} = {body};\n")
}

fn generate_enum_type(e: &RustEnum, ctx: &GeneratorContext) -> String {
    let name = declaration(&e.name, &e.generics, ctx);
    if e.variants.is_empty() {
        return format!("export type {name} = never;\n");
    }
    let mut out = format!("export type {name} =");
    let info = ctx.info.get(&e.name);
    for (index, variant) in e.variants.iter().enumerate() {
        let repr = if info.is_some_and(|info| info.untagged.contains(&index)) {
            &EnumRepresentation::Untagged
        } else {
            &e.representation
        };
        out.push_str("\n  | ");
        let options = info.and_then(|m| m.tuple_options.get(&index));
        out.push_str(&generate_variant(
            variant,
            repr,
            options.map(Vec::as_slice),
            ctx,
        ));
    }
    out.push_str(";\n");
    out
}

fn generate_variant(
    variant: &EnumVariant,
    repr: &EnumRepresentation,
    options: Option<&[bool]>,
    ctx: &GeneratorContext,
) -> String {
    let value = literal(&variant.name);
    let tagged = |key: &str| format!("{}: {value}", property(key));
    if let EnumRepresentation::Internal { tag } = repr {
        let tag = tagged(tag);
        return match &variant.data {
            VariantData::Unit => format!("{{ {tag} }}"),
            VariantData::Struct(fields) => object(fields, Some(tag), false, ctx),
            VariantData::Tuple(types) if types.len() == 1 && options.is_none() => {
                let expanded = ctx.expand_alias(&types[0]);
                let ty = expanded.as_ref().unwrap_or(&types[0]);
                if ctx.unit(ty) {
                    format!("{{ {tag} }}")
                } else if let Some(item) = string_map(ty, ctx) {
                    let values = format!("{} | {value}", rust_to_typescript(item, ctx));
                    let map = dictionary(None, &values, ctx.references_alias(item), ctx);
                    format!("({{ {tag} }} & {map})")
                } else {
                    let inner = rust_to_typescript(ty, ctx);
                    format!("({{ {tag} }} & {inner})")
                }
            }
            VariantData::Tuple(_) => {
                crate::diagnostics::warn(format!(
                    "Internal tagging does not support tuple variant '{value}'. Use external or adjacent tagging."
                ));
                format!("{{ {tag} }}")
            }
        };
    }
    let payload = match &variant.data {
        VariantData::Unit => None,
        VariantData::Struct(fields) => Some(object(fields, None, false, ctx)),
        VariantData::Tuple(types) if types.len() == 1 && options.is_none() => {
            Some(rust_to_typescript(&types[0], ctx))
        }
        VariantData::Tuple(types) => Some(tuple(
            types
                .iter()
                .enumerate()
                .map(|(i, ty)| (ty, options.is_some_and(|flags| flags[i]))),
            ctx,
        )),
    };
    match repr {
        EnumRepresentation::External => match payload {
            None => value,
            Some(inner) => format!("{{ {}: {inner} }}", property(&variant.name)),
        },
        EnumRepresentation::Adjacent { tag, content } => match payload {
            None => format!("{{ {} }}", tagged(tag)),
            Some(inner) => format!("{{ {}; {}: {inner} }}", tagged(tag), property(content)),
        },
        EnumRepresentation::Untagged => payload.unwrap_or_else(|| "null".into()),
        EnumRepresentation::Internal { .. } => unreachable!(),
    }
}

#[cfg(test)]
mod tests;
