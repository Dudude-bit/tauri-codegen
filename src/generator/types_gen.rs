use crate::models::{
    EnumRepresentation, EnumVariant, RustEnum, RustStruct, RustType, RustTypeAlias, StructField,
    StructShape, VariantData,
};

use super::{
    names::{literal, property, type_binding},
    type_mapper::rust_to_typescript,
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
        || structs
            .iter()
            .flat_map(|s| &s.fields)
            .any(|f| f.ty.uses_channel())
        || aliases.iter().any(|a| a.target.uses_channel());
    for e in enums {
        if channel {
            break;
        }
        e.visit_types(|ty| channel |= ty.uses_channel());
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
    let name = ctx.format_type_name(name);
    if generics.is_empty() {
        return name;
    }
    let params: Vec<_> = generics
        .iter()
        .map(|p| type_binding(p.trim_start_matches("r#").to_owned()))
        .collect();
    format!("{name}<{}>", params.join(", "))
}

fn render_field(field: &StructField, ctx: &GeneratorContext) -> String {
    let ty = match &field.ty {
        RustType::Option(inner) if field.use_optional => inner.as_ref(),
        other => other,
    };
    let marker = if field.use_optional { "?" } else { "" };
    format!(
        "{}{marker}: {}",
        property(&field.name),
        rust_to_typescript(ty, ctx)
    )
}

fn flatten(field: &StructField, ctx: &GeneratorContext) -> String {
    let (ty, partial) = match &field.ty {
        RustType::Option(inner) => (inner.as_ref(), true),
        ty => (ty, field.use_optional),
    };
    if let RustType::Custom { name, .. } = ty {
        let simple = crate::utils::simple_name(name);
        if ctx.is_enum(simple) {
            crate::diagnostics::warn(format!(
                "#[serde(flatten)] on field '{}' targets enum '{simple}'. Only variants that serialize as a map can be flattened.",
                field.name
            ));
        }
    }
    let value = rust_to_typescript(ty, ctx);
    if partial {
        format!("{}<{value}>", ctx.builtin("Partial"))
    } else {
        value
    }
}

fn object(
    fields: &[StructField],
    tag: Option<String>,
    multiline: bool,
    ctx: &GeneratorContext,
) -> String {
    let mut props: Vec<_> = tag.into_iter().collect();
    let mut parts = Vec::new();
    for field in fields {
        if field.is_flatten {
            parts.push(flatten(field, ctx));
        } else {
            props.push(render_field(field, ctx));
        }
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

fn tuple<'a>(types: impl Iterator<Item = &'a RustType>, ctx: &GeneratorContext) -> String {
    let fields: Vec<_> = types.map(|ty| rust_to_typescript(ty, ctx)).collect();
    format!("[{}]", fields.join(", "))
}

fn generate_interface(s: &RustStruct, ctx: &GeneratorContext) -> String {
    let name = declaration(&s.name, &s.generics, ctx);
    let body = match s.shape {
        StructShape::Unit => "null".into(),
        StructShape::Newtype if s.fields.len() == 1 => rust_to_typescript(&s.fields[0].ty, ctx),
        StructShape::Tuple => tuple(s.fields.iter().map(|f| &f.ty), ctx),
        _ => {
            let body = object(&s.fields, None, true, ctx);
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
    for variant in &e.variants {
        out.push_str("\n  | ");
        out.push_str(&generate_variant(variant, &e.representation, ctx));
    }
    out.push_str(";\n");
    out
}

fn generate_variant(
    variant: &EnumVariant,
    repr: &EnumRepresentation,
    ctx: &GeneratorContext,
) -> String {
    let value = literal(&variant.name);
    let tagged = |key: &str| format!("{}: {value}", property(key));
    if let EnumRepresentation::Internal { tag } = repr {
        let tag = tagged(tag);
        return match &variant.data {
            VariantData::Unit => format!("{{ {tag} }}"),
            VariantData::Struct(fields) => object(fields, Some(tag), false, ctx),
            VariantData::Tuple(types) if types.len() == 1 => {
                let inner = rust_to_typescript(&types[0], ctx);
                format!("({{ {tag} }} & {inner})")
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
        VariantData::Tuple(types) if types.len() == 1 => Some(rust_to_typescript(&types[0], ctx)),
        VariantData::Tuple(types) => Some(tuple(types.iter(), ctx)),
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
