//! Interpret all field, variant or container attributes in one pass.
use syn::{punctuated::Punctuated, Attribute, Expr, Lit, Meta, Token};

use crate::models::RustType;

#[derive(Debug, Default)]
pub(super) struct Attrs {
    pub rename: Option<String>,
    pub rename_all: Option<String>,
    pub rename_all_fields: Option<String>,
    pub tag: Option<String>,
    pub content: Option<String>,
    pub untagged: bool,
    pub skip: bool,
    pub flatten: bool,
    pub transparent: bool,
    pub default: bool,
    optional: bool,
    skip_if: Option<String>,
    with: Option<String>,
}

impl Attrs {
    pub fn parse(attrs: &[Attribute]) -> Self {
        let mut parsed = Self::default();
        for attr in attrs {
            let ts = attr.path().is_ident("ts");
            if !ts && !attr.path().is_ident("serde") {
                continue;
            }
            let Ok(items) = attr.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
            else {
                continue;
            };
            for meta in items {
                let path = meta.path();
                if ts {
                    parsed.optional |= path.is_ident("optional");
                } else if path.is_ident("rename") {
                    merge_rename(&mut parsed.rename, &meta);
                } else if path.is_ident("rename_all") {
                    merge_rename(&mut parsed.rename_all, &meta);
                } else if path.is_ident("rename_all_fields") {
                    merge_rename(&mut parsed.rename_all_fields, &meta);
                } else if path.is_ident("tag") {
                    parsed.tag = value(&meta);
                } else if path.is_ident("content") {
                    parsed.content = value(&meta);
                } else if path.is_ident("with") {
                    parsed.with = value(&meta);
                } else if path.is_ident("skip_serializing_if") {
                    parsed.skip_if = value(&meta);
                } else {
                    parsed.skip |= path.is_ident("skip");
                    parsed.flatten |= path.is_ident("flatten");
                    parsed.transparent |= path.is_ident("transparent");
                    parsed.default |= path.is_ident("default");
                    parsed.untagged |= path.is_ident("untagged");
                }
            }
        }
        parsed
    }

    pub fn resolve_adapter(&mut self, scope: &crate::resolver::TypeScope<'_>) {
        if let Some(adapter) = &self.with {
            if let Ok(path) = syn::parse_str::<syn::Path>(adapter) {
                self.with = scope.resolve(&path);
            }
        }
    }

    pub fn wire_type(&self, ty: RustType) -> RustType {
        let Some(adapter) = self
            .with
            .as_deref()
            .and_then(|s| {
                s.trim_start_matches("::")
                    .strip_prefix("jiff::fmt::serde::timestamp::")
            })
            .and_then(|s| s.split_once("::"))
        else {
            return ty;
        };
        match adapter {
            ("second" | "millisecond" | "microsecond" | "nanosecond", "required") => {
                RustType::Primitive("i64".into())
            }
            ("second" | "millisecond" | "microsecond" | "nanosecond", "optional") => {
                RustType::Option(Box::new(RustType::Primitive("i64".into())))
            }
            _ => ty,
        }
    }

    pub fn field_type(
        &self,
        ty: RustType,
        container_default: bool,
        field: &str,
        warnings: &mut Vec<String>,
    ) -> (RustType, bool) {
        let ty = self.wire_type(ty);
        let option = matches!(&ty, RustType::Option(_));
        let alias = matches!(&ty, RustType::Custom { .. });
        if self.optional && !option && !alias {
            warnings.push(format!(
                "field '{field}': #[ts(optional)] is only valid on Option<T> fields, ignoring"
            ));
        }
        let omit_none = self
            .skip_if
            .as_deref()
            .is_some_and(|s| s.ends_with("::is_none"));
        if (option || alias) && (self.optional || omit_none) {
            return (ty, true);
        }
        let optional = self.default || container_default || self.skip_if.is_some();
        // The outer Option is consumed by the '?' marker. A defaulted
        // Option<T> may also be present with a JSON null value.
        if optional && (option || alias) && !self.flatten {
            (RustType::Option(Box::new(ty)), true)
        } else {
            (ty, optional)
        }
    }
}

fn merge_rename(target: &mut Option<String>, meta: &Meta) {
    if let Meta::List(list) = meta {
        if let Ok(items) = list.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated) {
            for item in items {
                if item.path().is_ident("serialize")
                    || (target.is_none() && item.path().is_ident("deserialize"))
                {
                    *target = value(&item);
                }
            }
        }
    } else {
        *target = value(meta);
    }
}

fn value(meta: &Meta) -> Option<String> {
    let Meta::NameValue(nv) = meta else {
        return None;
    };
    let Expr::Lit(lit) = &nv.value else {
        return None;
    };
    let Lit::Str(s) = &lit.lit else { return None };
    Some(s.value())
}

pub(super) fn rename_field(name: &str, rule: Option<&str>) -> Option<String> {
    let rule = rule?;
    Some(match rule {
        "lowercase" | "snake_case" => name.into(),
        "UPPERCASE" | "SCREAMING_SNAKE_CASE" => name.to_ascii_uppercase(),
        "kebab-case" => name.replace('_', "-"),
        "SCREAMING-KEBAB-CASE" => name.to_ascii_uppercase().replace('_', "-"),
        "camelCase" | "PascalCase" => {
            let mut out = String::with_capacity(name.len());
            for word in name.split('_').filter(|w| !w.is_empty()) {
                let mut chars = word.chars();
                if let Some(first) = chars.next() {
                    out.push(if out.is_empty() && rule == "camelCase" {
                        first.to_ascii_lowercase()
                    } else {
                        first.to_ascii_uppercase()
                    });
                    out.push_str(chars.as_str());
                }
            }
            out
        }
        _ => {
            crate::diagnostics::warn(format!(
                "Unknown rename_all convention '{rule}', using original name"
            ));
            name.into()
        }
    })
}

// Serde treats each capital in a variant as a boundary, including acronyms.
pub(super) fn rename_variant(name: &str, rule: Option<&str>) -> Option<String> {
    let rule = rule?;
    match rule {
        "PascalCase" => Some(name.into()),
        "lowercase" => Some(name.to_ascii_lowercase()),
        "UPPERCASE" => Some(name.to_ascii_uppercase()),
        "camelCase" => {
            let mut out = name.to_owned();
            if let Some(first) = out.get_mut(..1) {
                first.make_ascii_lowercase();
            }
            Some(out)
        }
        "snake_case" | "kebab-case" | "SCREAMING_SNAKE_CASE" | "SCREAMING-KEBAB-CASE" => {
            let mut snake = String::with_capacity(name.len());
            for c in name.chars() {
                if c.is_uppercase() && !snake.is_empty() {
                    snake.push('_');
                }
                snake.push(c.to_ascii_lowercase());
            }
            rename_field(&snake, Some(rule))
        }
        _ => rename_field(name, Some(rule)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Parse a snippet of Rust source and hand back its first item's attrs.
    fn attrs_of(src: &str) -> Vec<syn::Attribute> {
        let file: syn::File = syn::parse_str(src).expect("valid Rust source");
        match &file.items[0] {
            syn::Item::Enum(item) => item.attrs.clone(),
            syn::Item::Struct(item) => item.attrs.clone(),
            _ => panic!("first item must be struct or enum"),
        }
    }

    #[test]
    fn parse_container_attrs_collects_all_keys_in_one_pass() {
        let attrs = attrs_of(
            r#"
            #[derive(Serialize, Deserialize)]
            #[serde(rename_all = "snake_case", tag = "kind", content = "data")]
            pub enum E { A, B }
            "#,
        );
        let parsed = Attrs::parse(&attrs);
        assert_eq!(parsed.rename_all.as_deref(), Some("snake_case"));
        assert_eq!(parsed.tag.as_deref(), Some("kind"));
        assert_eq!(parsed.content.as_deref(), Some("data"));
        assert!(!parsed.untagged);
    }

    #[test]
    fn parse_container_attrs_picks_up_attrs_spread_across_multiple_attributes() {
        // Users sometimes spread options across two attributes; the walker
        // must aggregate across every `#[serde(...)]` it sees.
        let attrs = attrs_of(
            r#"
            #[derive(Serialize)]
            #[serde(rename_all = "camelCase")]
            #[serde(tag = "type")]
            pub struct S;
            "#,
        );
        let parsed = Attrs::parse(&attrs);
        assert_eq!(parsed.rename_all.as_deref(), Some("camelCase"));
        assert_eq!(parsed.tag.as_deref(), Some("type"));
    }

    #[test]
    fn untagged_sets_flag_even_alongside_rename_all() {
        let attrs = attrs_of(
            r#"
            #[derive(Serialize)]
            #[serde(untagged, rename_all = "lowercase")]
            pub enum E { A, B }
            "#,
        );
        let parsed = Attrs::parse(&attrs);
        assert!(parsed.untagged);
        assert_eq!(parsed.rename_all.as_deref(), Some("lowercase"));
    }
}
