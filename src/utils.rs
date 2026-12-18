//! Tauri uses heck for command argument keys. Serde has separate naming rules.
use heck::{
    ToKebabCase, ToLowerCamelCase, ToShoutyKebabCase, ToShoutySnakeCase, ToSnakeCase,
    ToUpperCamelCase,
};

pub fn to_camel_case(s: &str) -> String {
    s.to_lower_camel_case()
}

pub fn to_pascal_case(s: &str) -> String {
    s.to_upper_camel_case()
}

pub fn to_snake_case(s: &str) -> String {
    s.to_snake_case()
}

pub fn to_screaming_snake_case(s: &str) -> String {
    s.to_shouty_snake_case()
}

pub fn to_kebab_case(s: &str) -> String {
    s.to_kebab_case()
}

pub fn to_screaming_kebab_case(s: &str) -> String {
    s.to_shouty_kebab_case()
}

pub(crate) fn rust_name(name: &syn::Ident) -> String {
    use syn::ext::IdentExt;
    name.unraw().to_string()
}

pub(crate) fn string_value(meta: &syn::Meta) -> Option<String> {
    let syn::Meta::NameValue(nv) = meta else {
        return None;
    };
    let syn::Expr::Lit(lit) = &nv.value else {
        return None;
    };
    let syn::Lit::Str(s) = &lit.lit else {
        return None;
    };
    Some(s.value())
}

pub fn simple_name(path: &str) -> &str {
    path.rsplit("::").next().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snake_case_basic() {
        assert_eq!(to_snake_case("user_id"), "user_id");
        assert_eq!(to_snake_case("userId"), "user_id");
        assert_eq!(to_snake_case("GetUser"), "get_user");
        assert_eq!(to_snake_case("hello"), "hello");
    }

    #[test]
    fn snake_case_acronyms() {
        assert_eq!(to_snake_case("HTTPServer"), "http_server");
        assert_eq!(to_snake_case("URLParser"), "url_parser");
        assert_eq!(to_snake_case("XMLHttp"), "xml_http");
        assert_eq!(to_snake_case("HTTP"), "http");
        assert_eq!(to_snake_case("ABC"), "abc");
        assert_eq!(to_snake_case("ParseJSON"), "parse_json");
    }

    #[test]
    fn snake_case_digits_and_separators() {
        assert_eq!(to_snake_case("foo1Bar"), "foo1_bar");
        assert_eq!(to_snake_case("get_user_1"), "get_user_1");
        assert_eq!(to_snake_case("user-id"), "user_id");
    }

    #[test]
    fn camel_case_basic() {
        assert_eq!(to_camel_case("get_user"), "getUser");
        assert_eq!(to_camel_case("get_user_by_id"), "getUserById");
        assert_eq!(to_camel_case("hello"), "hello");
        // All-caps one-word input is a single word → fully lowercase.
        // The previous implementation returned "hELLO", which no language's
        // camelCase convention allows.
        assert_eq!(to_camel_case("HELLO"), "hello");
    }

    #[test]
    fn camel_case_edge_cases() {
        assert_eq!(to_camel_case("get__user"), "getUser");
        assert_eq!(to_camel_case("_private"), "private");
        assert_eq!(to_camel_case("__private_field"), "privateField");
        assert_eq!(to_camel_case("trailing_"), "trailing");
        assert_eq!(to_camel_case("a"), "a");
        assert_eq!(to_camel_case("get_user_1"), "getUser1");
    }

    #[test]
    fn camel_case_already_camel() {
        assert_eq!(to_camel_case("getUser"), "getUser");
        assert_eq!(to_camel_case("getUserById"), "getUserById");
    }

    #[test]
    fn camel_case_acronyms() {
        assert_eq!(to_camel_case("HTTPServer"), "httpServer");
        assert_eq!(to_camel_case("URLParser"), "urlParser");
        assert_eq!(to_camel_case("ParseJSON"), "parseJson");
    }

    #[test]
    fn pascal_case_from_snake() {
        assert_eq!(to_pascal_case("user_id"), "UserId");
        assert_eq!(to_pascal_case("get_user_by_id"), "GetUserById");
        assert_eq!(to_pascal_case("hello"), "Hello");
    }

    #[test]
    fn pascal_case_round_trip_from_pascal() {
        assert_eq!(to_pascal_case("GetUser"), "GetUser");
        // `HTTP` is now treated as one lowercase word and title-cased:
        // `Http`. The previous behaviour kept the all-caps form, but that
        // only happened by accident of the buggy snake-case split.
        assert_eq!(to_pascal_case("HTTP"), "Http");
        assert_eq!(to_pascal_case("HTTPServer"), "HttpServer");
    }

    #[test]
    fn pascal_case_edge_cases() {
        assert_eq!(to_pascal_case(""), "");
        assert_eq!(to_pascal_case("a"), "A");
        assert_eq!(to_pascal_case("get__user"), "GetUser");
    }

    #[test]
    fn simple_name_strips_path_segments() {
        assert_eq!(simple_name("crate::types::User"), "User");
        assert_eq!(simple_name("types::User"), "User");
        assert_eq!(simple_name("User"), "User");
        assert_eq!(simple_name(""), "");
        assert_eq!(simple_name("super::super::Foo"), "Foo");
    }

    #[test]
    fn kebab_and_screaming_forms() {
        assert_eq!(to_kebab_case("HTTPServer"), "http-server");
        assert_eq!(to_screaming_snake_case("HTTPServer"), "HTTP_SERVER");
        assert_eq!(to_screaming_kebab_case("HTTPServer"), "HTTP-SERVER");
    }
}
