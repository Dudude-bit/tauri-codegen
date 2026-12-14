//! JavaScript bindings, object keys and wire strings have different grammars.
use std::borrow::Cow;

pub(super) fn literal(s: &str) -> String {
    serde_json::to_string(s).expect("a string always has a JSON representation")
}

pub(super) fn identifier(s: &str) -> bool {
    let mut chars = s.chars();
    chars
        .next()
        .is_some_and(|c| c == '_' || c == '$' || unicode_ident::is_xid_start(c))
        && chars.all(|c| c == '$' || unicode_ident::is_xid_continue(c))
}

pub(super) fn property(s: &str) -> Cow<'_, str> {
    if identifier(s) {
        Cow::Borrowed(s)
    } else {
        Cow::Owned(literal(s))
    }
}

pub(super) fn binding(mut s: String) -> String {
    if s.is_empty()
        || s.starts_with(|c: char| c.is_ascii_digit())
        || matches!(
            s.as_str(),
            "arguments"
                | "await"
                | "break"
                | "case"
                | "catch"
                | "class"
                | "const"
                | "continue"
                | "debugger"
                | "default"
                | "delete"
                | "do"
                | "else"
                | "enum"
                | "eval"
                | "export"
                | "extends"
                | "false"
                | "finally"
                | "for"
                | "function"
                | "if"
                | "implements"
                | "import"
                | "in"
                | "instanceof"
                | "interface"
                | "let"
                | "new"
                | "null"
                | "package"
                | "private"
                | "protected"
                | "public"
                | "return"
                | "static"
                | "super"
                | "switch"
                | "this"
                | "throw"
                | "true"
                | "try"
                | "typeof"
                | "var"
                | "void"
                | "while"
                | "with"
                | "yield"
                | "invoke"
        )
    {
        s.insert(0, '_');
    }
    s
}

pub(super) fn type_binding(mut s: String) -> String {
    if matches!(
        s.as_str(),
        "any"
            | "bigint"
            | "boolean"
            | "never"
            | "number"
            | "object"
            | "string"
            | "symbol"
            | "undefined"
            | "unknown"
            | "intrinsic"
    ) {
        s.insert(0, '_');
    }
    binding(s)
}
