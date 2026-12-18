use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use crate::models::{CommandArg, RustType, TauriCommand};
use crate::utils::{simple_name, to_camel_case, to_pascal_case, to_snake_case};

use super::{
    names::{binding, literal, property},
    type_mapper::rust_to_typescript,
    GeneratorContext, HEADER,
};

/// Generate TypeScript commands file content.
pub fn generate_commands_file(
    commands: &[TauriCommand],
    types_file_path: &Path,
    commands_file_path: &Path,
    ctx: &GeneratorContext,
) -> String {
    let mut output = String::from(HEADER);
    if commands.is_empty() {
        output.push_str("export {};\n");
        return output;
    }
    let (types, channel) = collect_used_types(commands, ctx);
    output.push_str("import { invoke");
    if channel {
        output.push_str(", ");
        output.push_str(&ctx.channel_import());
    }
    output.push_str(" } from \"@tauri-apps/api/core\";\n");

    let mut imports: Vec<_> = types.into_iter().collect();
    if !imports.is_empty() {
        imports.sort();
        let path = calculate_relative_import(types_file_path, commands_file_path);
        output.push_str(&format!(
            "import type {{ {} }} from {};\n",
            imports.join(", "),
            literal(&path)
        ));
    }
    output.push('\n');
    for cmd in commands {
        output.push_str(&generate_command_function(cmd, ctx));
        output.push('\n');
    }
    output
}

/// Compute `(ts_alias_name, ts_inner_type)` pairs for all Channel args across
/// all commands. These are written as `export type Foo = Bar;` lines in types.ts.
///
/// `upload(on_progress: Channel<P>, on_done: Channel<D>)`:
///   → `("UploadOnProgressChannelType", "P")`, `("UploadOnDoneChannelType", "D")`
///
/// The arg name is always part of the alias so names stay stable when a
/// command gains a second channel.
pub fn collect_channel_type_aliases(
    commands: &[TauriCommand],
    ctx: &GeneratorContext,
) -> Vec<(String, String)> {
    let mut aliases = Vec::new();

    for cmd in commands {
        let pascal_cmd = to_pascal_case(&cmd.name);
        for arg in &cmd.args {
            let resolved = ctx.expand_alias(&arg.ty);
            if let RustType::Channel(inner) = resolved.as_ref().unwrap_or(&arg.ty) {
                let pascal_arg = to_pascal_case(&arg.name);
                aliases.push((
                    binding(format!("{pascal_cmd}{pascal_arg}ChannelType")),
                    rust_to_typescript(inner, ctx),
                ));
            }
        }
    }

    aliases
}

fn collect_used_types(
    commands: &[TauriCommand],
    ctx: &GeneratorContext,
) -> (HashSet<String>, bool) {
    let mut types = HashSet::new();
    let mut channel = false;
    for ty in commands.iter().flat_map(TauriCommand::types) {
        ty.walk_while(&mut |ty| {
            if !ctx.emits(ty) {
                return false;
            }
            match ty {
                RustType::Channel(_) => channel = true,
                RustType::Custom { name, .. }
                    if ctx.resolved(name) && name != crate::known_types::SERIALIZED_RESULT =>
                {
                    types.insert(ctx.format_type_name(simple_name(name)));
                }
                _ => {}
            }
            true
        });
    }
    (types, channel)
}

pub(super) fn function_name(cmd: &TauriCommand, ctx: &GeneratorContext) -> String {
    ctx.format_function_name(&to_camel_case(&cmd.name))
}

pub(super) fn argument_names(arg: &CommandArg, cmd: &TauriCommand) -> (String, String) {
    let camel = to_camel_case(&arg.name);
    let key = if cmd.rename_all.as_deref() == Some("snake_case") {
        to_snake_case(&arg.name)
    } else {
        camel.clone()
    };
    (binding(camel), key)
}

pub(crate) fn same_invocation(a: &TauriCommand, b: &TauriCommand) -> bool {
    a.source_file == b.source_file
        && a.name == b.name
        && a.return_type == b.return_type
        && a.args == b.args
        && a.args
            .iter()
            .all(|arg| argument_names(arg, a) == argument_names(arg, b))
}

fn generate_command_function(cmd: &TauriCommand, ctx: &GeneratorContext) -> String {
    let name = function_name(cmd, ctx);
    let mut params = Vec::with_capacity(cmd.args.len());
    let mut pairs = Vec::with_capacity(cmd.args.len());
    for arg in &cmd.args {
        let (param, key) = argument_names(arg, cmd);
        let ty = rust_to_typescript(&arg.ty, ctx);
        params.push(format!("{param}: {ty}"));
        pairs.push(if key == param {
            param
        } else {
            format!("{}: {param}", property(&key))
        });
    }
    let params = params.join(", ");
    let args = if pairs.is_empty() {
        String::new()
    } else {
        format!(", {{ {} }}", pairs.join(", "))
    };
    let ret = cmd
        .return_type
        .as_ref()
        .map(|ty| match ty {
            RustType::Unit => "void".into(),
            RustType::Result(ok) if **ok == RustType::Unit => "void".into(),
            _ => rust_to_typescript(ty, ctx),
        })
        .unwrap_or_else(|| "void".into());
    let promise = ctx.builtin("Promise");
    let wire = literal(&cmd.name);
    format!(
        "export async function {name}({params}): {promise}<{ret}> {{\n  return invoke<{ret}>({wire}{args});\n}}\n"
    )
}

fn normalized(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    let absolute = std::env::current_dir().unwrap_or_default().join(path);
    for part in absolute.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            _ => result.push(part),
        }
    }
    result
}

fn calculate_relative_import(types_file: &Path, commands_file: &Path) -> String {
    let types = normalized(types_file);
    let commands = normalized(commands_file);
    let from = commands.parent().unwrap_or(Path::new("")).components();
    let to = types.parent().unwrap_or(Path::new("")).components();
    let common = from
        .clone()
        .zip(to.clone())
        .take_while(|(a, b)| a == b)
        .count();
    let up = from.skip(common).count();
    let mut path = if up == 0 {
        "./".into()
    } else {
        "../".repeat(up)
    };
    for part in to.skip(common) {
        path.push_str(&part.as_os_str().to_string_lossy());
        path.push('/');
    }
    path.push_str(&types.file_stem().unwrap_or_default().to_string_lossy());
    path
}

#[cfg(test)]
mod tests;
