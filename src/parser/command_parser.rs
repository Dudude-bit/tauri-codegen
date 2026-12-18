use crate::models::{CommandArg, RustType, TauriCommand};
use crate::resolver::{ModuleResolver, TypeScope};
use anyhow::Result;
use std::path::Path;
use syn::{ext::IdentExt, FnArg, ReturnType};

use super::type_extractor::parse_in_scope;

/// Parse a Rust source file and extract Tauri commands.
///
/// Looks for `#[tauri::command]` (or `#[command]`) on free fns, impl
/// methods, and items inside inline `mod` blocks at any depth.
pub fn parse_commands(content: &str, source_file: &Path) -> Result<Vec<TauriCommand>> {
    let syntax = syn::parse_file(content)?;
    let resolver = ModuleResolver::for_items(&syntax.items);
    Ok(
        commands_in_scope(&syntax.items, source_file, &resolver, false)
            .into_iter()
            .map(|(_, cmd)| cmd)
            .collect(),
    )
}

/// Parse commands from `cargo expand` output. Tauri replaces the attribute
/// with a sibling `use __cmd__name` item. Unformatted expansion also retains
/// the name and wrapper macros that describe the wire keys.
pub fn parse_expanded_commands(content: &str, source_file: &Path) -> Result<Vec<TauriCommand>> {
    let syntax = syn::parse_file(content)?;
    let resolver = ModuleResolver::for_items(&syntax.items);
    Ok(
        commands_in_scope(&syntax.items, source_file, &resolver, true)
            .into_iter()
            .map(|(_, cmd)| cmd)
            .collect(),
    )
}

// Import aliases may be declared in files we have not yet seen. Retain
// candidate signatures and model attributes, without bodies or rustdoc.
pub(crate) fn retain_bindings(items: &mut Vec<syn::Item>) {
    fn candidate(attr: &syn::Attribute) -> bool {
        let path = attr.path();
        !matches!(attr.meta, syn::Meta::NameValue(_))
            && !path.is_ident("test")
            && !path.is_ident("cfg")
            && !path.is_ident("allow")
    }
    fn model(attr: &syn::Attribute) -> bool {
        attr.path().is_ident("serde") || attr.path().is_ident("ts")
    }
    items.retain_mut(|item| match item {
        syn::Item::Struct(s) => {
            s.attrs.retain(model);
            for field in &mut s.fields {
                field.attrs.retain(model);
            }
            true
        }
        syn::Item::Enum(e) => {
            e.attrs.retain(model);
            for variant in &mut e.variants {
                variant.attrs.retain(model);
                for field in &mut variant.fields {
                    field.attrs.retain(model);
                }
            }
            true
        }
        syn::Item::Type(t) => {
            t.attrs.clear();
            true
        }
        syn::Item::Fn(f) if f.attrs.iter().any(candidate) => {
            f.attrs.retain(candidate);
            f.block.stmts = Vec::new();
            true
        }
        syn::Item::Impl(block) => {
            block.items.retain_mut(|item| match item {
                syn::ImplItem::Fn(f) if f.attrs.iter().any(candidate) => {
                    f.attrs.retain(candidate);
                    f.block.stmts = Vec::new();
                    true
                }
                _ => false,
            });
            block.items.shrink_to_fit();
            !block.items.is_empty()
        }
        syn::Item::Use(_) => true,
        syn::Item::Mod(m) => {
            m.attrs.retain(|a| a.path().is_ident("path"));
            if let Some((_, inner)) = &mut m.content {
                retain_bindings(inner);
            }
            true
        }
        _ => false,
    });
    items.shrink_to_fit();
}

pub(crate) fn commands_in_scope(
    items: &[syn::Item],
    source_file: &Path,
    resolver: &ModuleResolver,
    expanded: bool,
) -> Vec<(String, TauriCommand)> {
    let mut commands = Vec::new();
    walk_for_commands(
        items,
        expanded,
        source_file,
        &resolver.type_scope(source_file),
        &mut commands,
    );
    commands
}

fn walk_for_commands(
    items: &[syn::Item],
    expanded: bool,
    source_file: &Path,
    scope: &TypeScope<'_>,
    out: &mut Vec<(String, TauriCommand)>,
) {
    let mut markers = std::collections::HashSet::new();
    let mut names = std::collections::HashMap::new();
    let mut snake_case = std::collections::HashSet::new();
    if expanded {
        for item in items {
            if let syn::Item::Use(u) = item {
                walk_use_tree(&u.tree, &mut markers);
            } else if let syn::Item::Macro(m) = item {
                if let Some((ident, wire_name)) = expanded_name(m) {
                    names.insert(ident, wire_name);
                } else if let Some(ident) = &m.ident {
                    if let Some(name) = ident.to_string().strip_prefix("__cmd__") {
                        let tokens = syn::buffer::TokenBuffer::new2(m.mac.tokens.clone());
                        if wrapper_uses_snake_case(tokens.begin()) {
                            snake_case.insert(name.to_owned());
                        }
                    }
                }
            }
        }
    }
    let command = |sig: &syn::Signature, attrs: &[syn::Attribute]| {
        let attr = attrs.iter().find(|attr| is_tauri_command_attr(attr, scope));
        let ident = crate::utils::rust_name(&sig.ident);
        if expanded {
            if !markers.contains(&ident) {
                return None;
            }
        } else if attr.is_none() {
            return None;
        }
        let mut cmd = parse_command_from_signature(sig, attr, source_file, scope);
        if snake_case.contains(&ident) {
            cmd.rename_all = Some("snake_case".into());
        }
        if let Some(name) = names.get(&ident) {
            cmd.name.clone_from(name);
        }
        Some((format!("{}::{ident}", scope.module), cmd))
    };
    for item in items {
        match item {
            syn::Item::Fn(f) => out.extend(command(&f.sig, &f.attrs)),
            syn::Item::Impl(block) => {
                for method in &block.items {
                    if let syn::ImplItem::Fn(f) = method {
                        out.extend(command(&f.sig, &f.attrs));
                    }
                }
            }
            syn::Item::Mod(m) => {
                if let Some((_, inner)) = &m.content {
                    walk_for_commands(inner, expanded, source_file, &scope.child(&m.ident), out);
                }
            }
            _ => {}
        }
    }
}

fn walk_use_tree(tree: &syn::UseTree, names: &mut std::collections::HashSet<String>) {
    match tree {
        syn::UseTree::Path(path) => walk_use_tree(&path.tree, names),
        syn::UseTree::Group(group) => {
            for inner in &group.items {
                walk_use_tree(inner, names);
            }
        }
        syn::UseTree::Name(name) => {
            let ident = name.ident.to_string();
            if let Some(stripped) = ident.strip_prefix("__cmd__") {
                names.insert(stripped.to_string());
            }
        }
        syn::UseTree::Rename(rename) => {
            let ident = rename.ident.to_string();
            if let Some(stripped) = ident.strip_prefix("__cmd__") {
                names.insert(stripped.to_string());
            }
        }
        syn::UseTree::Glob(_) => {}
    }
}

// The wrapper only contains generated IPC calls. Of Tauri's two argument
// conventions, only snake_case can produce an underscore in a literal key.
fn wrapper_uses_snake_case(mut tokens: syn::buffer::Cursor<'_>) -> bool {
    while !tokens.eof() {
        if let Some((group, _, _, rest)) = tokens.any_group() {
            if wrapper_uses_snake_case(group) {
                return true;
            }
            tokens = rest;
        } else if let Some((ident, rest)) = tokens.ident() {
            if ident == "key"
                && rest
                    .punct()
                    .filter(|(p, _)| p.as_char() == ':')
                    .and_then(|(_, value)| value.literal())
                    .is_some_and(|(key, _)| key.to_string().contains('_'))
            {
                return true;
            }
            tokens = rest;
        } else if let Some((_, rest)) = tokens.token_tree() {
            tokens = rest;
        } else {
            break;
        }
    }
    false
}

// Tauri emits a separate, module-local macro for an explicit wire name.
fn expanded_name(item: &syn::ItemMacro) -> Option<(String, String)> {
    let ident = item.ident.as_ref()?.to_string();
    let name = ident.strip_prefix("__tauri_command_name_")?;
    let value = item
        .mac
        .parse_body_with(|input: syn::parse::ParseStream<'_>| {
            let args;
            syn::parenthesized!(args in input);
            input.parse::<syn::Token![=>]>()?;
            let body;
            syn::braced!(body in input);
            let literal: syn::LitStr = body.parse()?;
            input.parse::<Option<syn::Token![;]>>()?;
            Ok(literal.value())
        })
        .ok()?;
    Some((name.to_owned(), value))
}

fn is_tauri_command_attr(attr: &syn::Attribute, scope: &TypeScope<'_>) -> bool {
    let path = attr.path();
    path.is_ident("command")
        || matches!(
            scope.resolve(path).as_deref(),
            Some("tauri::command" | "tauri_macros::command")
        )
}

/// Parse a function signature into a TauriCommand
fn parse_command_from_signature(
    sig: &syn::Signature,
    attr: Option<&syn::Attribute>,
    source_file: &Path,
    scope: &TypeScope<'_>,
) -> TauriCommand {
    let mut name = sig.ident.to_string();
    let mut rename_all = None;
    if let Some(attr) = attr.filter(|attr| matches!(attr.meta, syn::Meta::List(_))) {
        if let Err(err) = attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("rename") {
                name = meta.value()?.parse::<syn::LitStr>()?.value();
            } else if meta.path.is_ident("rename_all") {
                rename_all = Some(meta.value()?.parse::<syn::LitStr>()?.value());
            } else if meta.input.peek(syn::Token![=]) {
                meta.value()?.parse::<syn::Expr>()?;
            }
            Ok(())
        }) {
            crate::diagnostics::warn(format!(
                "Cannot read command attributes for '{name}': {err}"
            ));
        }
    }
    let args = sig
        .inputs
        .iter()
        .filter_map(|arg| parse_fn_arg(arg, scope))
        .collect();
    let return_type = parse_return_type(&sig.output, scope);

    TauriCommand {
        name,
        args,
        return_type,
        source_file: source_file.to_path_buf(),
        rename_all,
    }
}

/// Parse a function argument
fn parse_fn_arg(arg: &FnArg, scope: &TypeScope<'_>) -> Option<CommandArg> {
    match arg {
        FnArg::Typed(pat_type) => {
            // Extract argument name from pattern
            let name = match pat_type.pat.as_ref() {
                syn::Pat::Ident(ident) => ident.ident.unraw().to_string(),
                syn::Pat::Struct(s) => s.path.segments.last()?.ident.to_string(),
                syn::Pat::TupleStruct(s) => s.path.segments.last()?.ident.to_string(),
                syn::Pat::Wild(_) => String::new(),
                _ => return None,
            };

            let ty = parse_in_scope(&pat_type.ty, &Default::default(), scope);

            Some(CommandArg { name, ty })
        }
        FnArg::Receiver(_) => None, // Skip self arguments
    }
}

/// Parse the return type of a function
fn parse_return_type(return_type: &ReturnType, scope: &TypeScope<'_>) -> Option<RustType> {
    match return_type {
        ReturnType::Default => None,
        ReturnType::Type(_, ty) => {
            let rust_type = parse_in_scope(ty, &Default::default(), scope);
            match rust_type {
                RustType::Unit => None,
                _ => Some(rust_type.as_command_result().unwrap_or(rust_type)),
            }
        }
    }
}

#[cfg(test)]
mod tests;
