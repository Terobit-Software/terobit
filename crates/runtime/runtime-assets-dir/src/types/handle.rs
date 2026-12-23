use std::fmt::Display;

/// A handle that refers to an asset.
///
/// Format: `namespace:handle`.
///
/// Restrictions:
///
/// | Namespace | Handle |
/// | :--- | :--- |
/// | 20 characters or less | 256 characters or less |
/// |`a-z`|`a-z`|
/// |     |`A-Z`|
/// |     |`0-9`|
/// |     |`-` or `_`|
/// |     |`.`|
/// |     |`/`|
///
/// There should be exactly ONE `:`, only between `namespace` and `handle`.
///
/// This is just an ID wrapper, it does not guarantee the asset exists.
#[derive(Debug, Clone)]
pub struct AssetHandle {
    /// The namespace this handle belongs to. Namespaces are
    /// first-come-first-served, they are globally unique and any pack that
    /// attempts to use one already reserved is rejected.
    namespace: String,
    /// The identification part of the handle, the actual handle itself.
    handle: String,
}

impl AssetHandle {
    /// Creates a new asset handle from a `namespace` and a `handle`.
    #[must_use]
    pub fn new(namespace: String, handle: String) -> Self {
        Self::from(namespace + ":" + &handle)
    }

    /// Returns the namespace.
    #[must_use]
    pub fn namespace(&self) -> &str {
        &self.namespace
    }

    /// Returns the namespace.
    #[must_use]
    pub fn handle(&self) -> &str {
        &self.handle
    }
}

impl From<String> for AssetHandle {
    fn from(value: String) -> Self {
        Self::from(value.as_str())
    }
}

impl From<&str> for AssetHandle {
    fn from(value: &str) -> Self {
        let parts: Vec<&str> = value.split(':').collect();
        if parts.len() != 2 {
            return Self {
                namespace: "invalid".to_owned(),
                handle: "not/exactly/two/colons".to_owned(),
            };
        }

        if let Some(part1) = parts.get(0) {
            if part1.len() > 20 {
                return Self {
                    namespace: "invalid".to_owned(),
                    handle: "namespace/too/long".to_owned(),
                };
            }
        } else {
            return Self {
                namespace: "invalid".to_owned(),
                handle: "geniunely/how/did/you/do/this".to_owned(),
            };
        }

        if let Some(part2) = parts.get(1) {
            if part2.len() > 256 {
                return Self {
                    namespace: "invalid".to_owned(),
                    handle: "id/too/long".to_owned(),
                };
            }
        } else {
            return Self {
                namespace: "invalid".to_owned(),
                handle: "geniunely/how/did/you/do/this".to_owned(),
            };
        }

        fn is_all_ascii_lowercase(s: &str) -> bool {
            s.chars().all(|c| c.is_ascii_lowercase())
        }

        fn is_valid_handle_part(s: &str) -> bool {
            s.chars().all(|c| {
                c.is_ascii_alphabetic()
                    || c.is_ascii_digit()
                    || c == '_'
                    || c == '-'
                    || c == '/'
                    || c == '.'
            })
        }

        let namespace = parts[0];
        let handle = parts[1];

        if !is_all_ascii_lowercase(namespace) {
            return Self {
                namespace: "invalid".to_owned(),
                handle: "namespace/isnt/all/lowercase/ascii".to_owned(),
            };
        }

        if !is_valid_handle_part(handle) {
            return Self {
                namespace: "invalid".to_owned(),
                handle: "handle/has/invalid/part".to_owned(),
            };
        }

        Self {
            namespace: namespace.to_owned(),
            handle: handle.to_owned(),
        }
    }
}

impl Display for AssetHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.namespace, self.handle)
    }
}
