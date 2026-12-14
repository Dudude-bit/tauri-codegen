//! Validate the names *after* casing, renaming and prefix/suffix application.
use std::collections::HashSet;

use anyhow::{ensure, Result};

use crate::config::NamingConfig;
use crate::models::{
    EnumRepresentation, RustEnum, RustStruct, RustType, RustTypeAlias, StructField, StructShape,
    TauriCommand, VariantData,
};

use super::{
    commands_gen::{argument_names, function_name},
    names::identifier,
    Declaration, GeneratorContext,
};

impl GeneratorContext {
    pub(crate) fn for_pipeline(
        naming: NamingConfig,
        commands: &[TauriCommand],
        structs: &[RustStruct],
        enums: &[RustEnum],
        aliases: &[RustTypeAlias],
        info: std::collections::HashMap<String, crate::parser::type_parser::ModelInfo>,
        unresolved: impl Iterator<Item = String>,
    ) -> Result<Self> {
        let mut ctx = Self::new(naming);
        ctx.info = info;
        ctx.unresolved.extend(unresolved);
        ctx.strict = true;
        for s in structs {
            ctx.register_type(&s.name);
            let declaration = match s.shape {
                StructShape::Named if !s.fields.iter().any(|field| field.is_flatten) => {
                    Declaration::Interface
                }
                StructShape::Unit => Declaration::Unit,
                _ => Declaration::Alias,
            };
            ctx.custom_types.insert(s.name.clone(), declaration);
            let tag = ctx
                .info
                .get(&s.name)
                .and_then(|info| info.tag.as_ref())
                .map(|(tag, _)| tag.as_str());
            field_names(&s.name, &s.fields, tag)?;
        }
        for e in enums {
            ctx.register_enum(&e.name);
            let tag = match &e.representation {
                EnumRepresentation::Internal { tag } => Some(tag.as_str()),
                EnumRepresentation::Adjacent { tag, content } => {
                    ensure!(
                        tag != content,
                        "Enum '{}' uses '{tag}' for both tag and content",
                        e.name
                    );
                    None
                }
                _ => None,
            };
            for (i, variant) in e.variants.iter().enumerate() {
                let tag = tag.filter(|_| {
                    !ctx.info
                        .get(&e.name)
                        .is_some_and(|info| info.untagged.contains(&i))
                });
                if let VariantData::Struct(fields) = &variant.data {
                    field_names(&e.name, fields, tag)?;
                }
            }
        }
        for alias in aliases {
            ctx.register_type(&alias.name);
            ctx.custom_types
                .insert(alias.name.clone(), Declaration::Alias);
            ctx.aliases.insert(alias.name.clone(), alias.clone());
        }
        let mut names = HashSet::new();
        for ty in ctx.custom_types.keys() {
            let name = ctx.format_type_name(ty);
            ensure!(identifier(&name), "Invalid TypeScript type name '{name}'");
            ensure!(
                names.insert(name.clone()),
                "Duplicate TypeScript type name '{name}'"
            );
        }

        let generics = structs
            .iter()
            .flat_map(|s| &s.generics)
            .chain(enums.iter().flat_map(|e| &e.generics))
            .chain(aliases.iter().flat_map(|a| &a.generics));
        names.extend(
            ["Record", "Partial", "Extract", "Promise", &ctx.channel_type]
                .into_iter()
                .map(String::from),
        );
        for param in generics {
            ctx.generic_names.entry(param.clone()).or_insert_with(|| {
                let mut name = super::names::type_binding(param.clone());
                while !names.insert(name.clone()) {
                    name.insert(0, '_');
                }
                name
            });
        }

        let mut functions = HashSet::new();
        for cmd in commands {
            let name = function_name(cmd, &ctx);
            ensure!(
                identifier(&name),
                "Invalid TypeScript function name '{name}'"
            );
            ensure!(
                functions.insert(name.clone()),
                "Duplicate TypeScript function name '{name}'"
            );
            let mut params = HashSet::new();
            let mut keys = HashSet::new();
            for arg in &cmd.args {
                let (param, key) = argument_names(arg, cmd);
                ensure!(
                    identifier(&param),
                    "Invalid parameter name '{param}' in '{name}'"
                );
                ensure!(
                    params.insert(param.clone()) && keys.insert(key.clone()),
                    "Conflicting parameter '{param}' or key '{key}' in '{name}'"
                );
                if let RustType::Channel(inner) = &arg.ty {
                    ctx.channel_in_alias |= ctx.uses_channel(inner);
                }
            }
        }
        Ok(ctx)
    }

    pub(crate) fn validate_channel_aliases(&self, aliases: &[(String, String)]) -> Result<()> {
        let mut names = HashSet::new();
        for (alias, _) in aliases {
            ensure!(identifier(alias), "Invalid channel alias '{alias}'");
            ensure!(
                names.insert(alias) && !self.exports.contains(alias),
                "Duplicate TypeScript type name '{alias}'"
            );
        }
        Ok(())
    }
}

fn field_names(owner: &str, fields: &[StructField], tag: Option<&str>) -> Result<()> {
    let mut names: HashSet<_> = tag.into_iter().collect();
    for field in fields.iter().filter(|field| !field.is_flatten) {
        ensure!(
            names.insert(&field.name),
            "Duplicate field '{}' on '{owner}'",
            field.name
        );
    }
    Ok(())
}
