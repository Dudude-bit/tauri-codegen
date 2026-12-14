//! Validate the names *after* casing, renaming and prefix/suffix application.
use std::collections::HashSet;

use anyhow::{ensure, Result};

use crate::config::NamingConfig;
use crate::models::{
    EnumRepresentation, RustEnum, RustStruct, RustType, RustTypeAlias, StructField, TauriCommand,
    VariantData,
};

use super::{
    commands_gen::{argument_names, function_name},
    names::identifier,
    GeneratorContext,
};

impl GeneratorContext {
    pub(crate) fn for_pipeline(
        naming: NamingConfig,
        commands: &[TauriCommand],
        structs: &[RustStruct],
        enums: &[RustEnum],
        aliases: &[RustTypeAlias],
    ) -> Result<Self> {
        let mut ctx = Self::new(naming);
        ctx.strict = true;
        for s in structs {
            ctx.register_type(&s.name);
            field_names(&s.name, &s.fields, None)?;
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
            for variant in &e.variants {
                if let VariantData::Struct(fields) = &variant.data {
                    field_names(&e.name, fields, tag)?;
                }
            }
        }
        for alias in aliases {
            ctx.register_type(&alias.name);
        }
        let mut names = HashSet::new();
        for ty in &ctx.custom_types {
            let name = ctx.format_type_name(ty);
            ensure!(identifier(&name), "Invalid TypeScript type name '{name}'");
            ensure!(
                names.insert(name.clone()),
                "Duplicate TypeScript type name '{name}'"
            );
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
                    ctx.channel_in_alias |= inner.uses_channel();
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
