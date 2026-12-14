/// Represents a Rust type
#[derive(Debug, Clone, PartialEq)]
pub enum RustType {
    /// Primitive types (String, i32, bool, etc.)
    Primitive(String),
    /// `Vec<T>`
    Vec(Box<RustType>),
    /// `Option<T>`
    Option(Box<RustType>),
    /// `Result<T, E>` - only Ok type is used for TypeScript generation
    Result(Box<RustType>),
    /// `HashMap<K, V>`
    HashMap {
        key: Box<RustType>,
        value: Box<RustType>,
    },
    /// Tuple types
    Tuple(Vec<RustType>),
    /// `tauri::ipc::Channel<T>` — streaming channel passed from the frontend.
    /// Unlike injected types (State, Window), this IS present in the TS signature.
    Channel(Box<RustType>),
    /// Reference to a custom type (struct or enum), optionally with bound
    /// generic arguments. `Page<User>` is `Custom { name: "Page", args:
    /// [Custom { name: "User", args: vec![] }] }`. `args` is empty for
    /// references without generic parameters.
    Custom { name: String, args: Vec<RustType> },
    /// Generic type parameter (T, U, K, V, etc.)
    Generic(String),
    /// Unit type ()
    Unit,
    /// Unknown type (fallback)
    Unknown(String),
}

/// Walk a `RustType` tree, invoking `visit` for every `Custom(name)` node.
///
/// Both the command collector (what types are reachable?) and the
/// import collector (what types are referenced in a generated file?)
/// need the same recursion; only the visitor action differs.
pub fn walk_custom_type_names<'a, F: FnMut(&'a str)>(ty: &'a RustType, visit: &mut F) {
    ty.walk(&mut |ty| {
        if let RustType::Custom { name, .. } = ty {
            visit(name);
        }
    });
}

impl RustType {
    pub(crate) fn walk<'a>(&'a self, visit: &mut impl FnMut(&'a Self)) {
        self.walk_while(&mut |ty| {
            visit(ty);
            true
        });
    }

    pub(crate) fn walk_while<'a>(&'a self, visit: &mut impl FnMut(&'a Self) -> bool) {
        if !visit(self) {
            return;
        }
        match self {
            Self::Custom { args, .. } | Self::Tuple(args) => {
                for arg in args {
                    arg.walk_while(visit);
                }
            }
            Self::Vec(inner) | Self::Option(inner) | Self::Result(inner) | Self::Channel(inner) => {
                inner.walk_while(visit)
            }
            Self::HashMap { key, value } => {
                key.walk_while(visit);
                value.walk_while(visit);
            }
            Self::Primitive(_) | Self::Generic(_) | Self::Unit | Self::Unknown(_) => {}
        }
    }

    pub(crate) fn rewrite(&mut self, visit: &mut impl FnMut(&mut Self)) {
        match self {
            Self::Custom { args, .. } | Self::Tuple(args) => {
                for arg in args {
                    arg.rewrite(visit);
                }
            }
            Self::Vec(inner) | Self::Option(inner) | Self::Result(inner) | Self::Channel(inner) => {
                inner.rewrite(visit)
            }
            Self::HashMap { key, value } => {
                key.rewrite(visit);
                value.rewrite(visit);
            }
            Self::Primitive(_) | Self::Generic(_) | Self::Unit | Self::Unknown(_) => {}
        }
        visit(self);
    }

    pub(crate) fn as_command_result(&self) -> Option<Self> {
        match self {
            Self::Custom { name, args } if name == crate::known_types::SERIALIZED_RESULT => {
                args.first().map(|ok| Self::Result(Box::new(ok.clone())))
            }
            _ => None,
        }
    }

    /// Shorthand for a non-generic `Custom` reference — avoids the
    /// `{ name: …, args: vec![] }` boilerplate at every construction site.
    pub fn custom(name: impl Into<String>) -> Self {
        RustType::Custom {
            name: name.into(),
            args: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn collect(ty: &RustType) -> Vec<String> {
        let mut set: HashSet<String> = HashSet::new();
        walk_custom_type_names(ty, &mut |n| {
            set.insert(n.to_string());
        });
        let mut out: Vec<String> = set.into_iter().collect();
        out.sort();
        out
    }

    #[test]
    fn simple_custom() {
        assert_eq!(collect(&RustType::custom("User")), vec!["User"]);
    }

    #[test]
    fn primitive_yields_nothing() {
        assert!(collect(&RustType::Primitive("String".into())).is_empty());
    }

    #[test]
    fn walks_into_vec() {
        let ty = RustType::Vec(Box::new(RustType::custom("Item")));
        assert_eq!(collect(&ty), vec!["Item"]);
    }

    #[test]
    fn walks_into_option() {
        let ty = RustType::Option(Box::new(RustType::custom("User")));
        assert_eq!(collect(&ty), vec!["User"]);
    }

    #[test]
    fn walks_into_result() {
        let ty = RustType::Result(Box::new(RustType::custom("Response")));
        assert_eq!(collect(&ty), vec!["Response"]);
    }

    #[test]
    fn walks_into_hashmap_key_and_value() {
        let ty = RustType::HashMap {
            key: Box::new(RustType::Primitive("String".into())),
            value: Box::new(RustType::custom("User")),
        };
        assert_eq!(collect(&ty), vec!["User"]);
    }

    #[test]
    fn walks_into_tuple() {
        let ty = RustType::Tuple(vec![
            RustType::custom("User"),
            RustType::custom("Item"),
            RustType::Primitive("i32".into()),
        ]);
        assert_eq!(collect(&ty), vec!["Item", "User"]);
    }

    #[test]
    fn deduplicates_repeated_names() {
        let ty = RustType::Tuple(vec![RustType::custom("User"), RustType::custom("User")]);
        assert_eq!(collect(&ty), vec!["User"]);
    }

    #[test]
    fn nested_containers() {
        let ty = RustType::Vec(Box::new(RustType::Option(Box::new(RustType::Custom {
            name: "User".into(),
            args: Vec::new(),
        }))));
        assert_eq!(collect(&ty), vec!["User"]);
    }
}
