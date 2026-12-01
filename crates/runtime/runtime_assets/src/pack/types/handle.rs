use runtime_consts::pack::SELF_NAMESPACE;
use snafu::{OptionExt, Snafu, ensure};
use std::fmt;
use std::str::FromStr;

/// an asset or module handle, `namespace:id`. always valid, since the only ways
/// to make one check it against the rule in the conventions doc
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AssetHandle {
    namespace: String,
    id: String,
}

/// why a string isn't a valid `namespace:id` handle
#[derive(Debug, Snafu)]
#[snafu(visibility(pub(crate)))]
pub enum HandleError {
    /// handle `handle` is missing a `namespace:` prefix, expected something
    /// like `self:<handle>`
    #[snafu(display(
        "handle `{handle}` is missing a `namespace:` prefix, expected something like `self:{handle}`"
    ))]
    MissingNamespace {
        /// the handle involved
        handle: String,
    },

    /// handle `namespace`:`id` has namespace `namespace`, but a namespace must
    /// be non-empty and only use lowercase `a-z`, `0-9`, `_` and `-`
    #[snafu(display(
        "handle `{namespace}:{id}` has namespace `{namespace}`, but a namespace must be non-empty and only use lowercase `a-z`, `0-9`, `_` and `-`"
    ))]
    InvalidNamespace {
        /// the namespace involved
        namespace: String,
        /// the id involved
        id: String,
    },

    /// handle `namespace`:`id` uses namespace `namespace`, but only
    /// `SELF_NAMESPACE` is supported for now
    #[snafu(display(
        "handle `{namespace}:{id}` uses namespace `{namespace}`, but only `{SELF_NAMESPACE}` is supported for now"
    ))]
    UnsupportedNamespace {
        /// the namespace involved
        namespace: String,
        /// the id involved
        id: String,
    },

    /// handle `namespace`:`id` has id `id`, but an id must be non-empty and
    /// only use lowercase `a-z`, `0-9`, `_`, `-` and `/`
    #[snafu(display(
        "handle `{namespace}:{id}` has id `{id}`, but an id must be non-empty and only use lowercase `a-z`, `0-9`, `_`, `-` and `/`"
    ))]
    InvalidId {
        /// the namespace involved
        namespace: String,
        /// the id involved
        id: String,
    },

    /// handle `namespace`:`id` is unknown and not found in the asset registry.
    #[snafu(display("handle `{namespace}:{id}` is unknown and not found in the asset registry."))]
    UknownHandle {
        /// the namespace involved
        namespace: String,
        /// the id involved
        id: String,
    },
}

impl AssetHandle {
    /// a handle for `namespace:id`
    ///
    /// # Errors
    ///
    /// Returns a [`HandleError`] if either part has characters a handle can't,
    /// or the namespace isn't supported.
    pub fn new(namespace: &str, id: &str) -> Result<Self, HandleError> {
        let allowed =
            |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-';

        ensure!(
            !namespace.is_empty() && namespace.chars().all(allowed),
            InvalidNamespaceSnafu { namespace, id }
        );
        ensure!(
            namespace == SELF_NAMESPACE,
            UnsupportedNamespaceSnafu { namespace, id }
        );
        ensure!(
            !id.is_empty() && id.chars().all(|c| allowed(c) || c == '/'),
            InvalidIdSnafu { namespace, id }
        );

        Ok(Self {
            namespace: namespace.to_owned(),
            id: id.to_owned(),
        })
    }

    /// the part before the `:`
    #[must_use]
    pub fn namespace(&self) -> &str {
        &self.namespace
    }

    /// the part after the `:`
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }
}

impl FromStr for AssetHandle {
    type Err = HandleError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (namespace, id) = s
            .split_once(':')
            .context(MissingNamespaceSnafu { handle: s })?;
        Self::new(namespace, id)
    }
}

impl fmt::Display for AssetHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.namespace, self.id)
    }
}

#[cfg(test)]
mod tests {
    use super::AssetHandle;

    #[test]
    fn parses_valid_handles() {
        for s in [
            "self:cube",
            "self:cube/material",
            "self:loot_tables",
            "self:a-1/b_2",
        ] {
            let handle: AssetHandle = s.parse().unwrap();
            assert_eq!(handle.to_string(), s);
        }
    }

    #[test]
    fn splits_namespace_and_id() {
        let handle: AssetHandle = "self:textures/grass".parse().unwrap();
        assert_eq!(handle.namespace(), "self");
        assert_eq!(handle.id(), "textures/grass");
        assert_eq!(handle, AssetHandle::new("self", "textures/grass").unwrap());
    }

    #[test]
    fn rejects_invalid_handles() {
        for s in [
            "cube",
            "self:",
            ":cube",
            "self:cube.material",
            "self:assets:name",
            "self:Cube",
            "other:cube",
            "self:cube material",
        ] {
            assert!(s.parse::<AssetHandle>().is_err(), "{s}");
        }
    }

    #[test]
    fn new_rejects_invalid_parts() {
        assert!(AssetHandle::new("self", "a:b").is_err());
        assert!(AssetHandle::new("", "cube").is_err());
        assert!(AssetHandle::new("self", "").is_err());
    }

    use super::HandleError;

    #[test]
    fn every_ascii_byte_in_an_id_is_judged_by_the_rule() {
        for byte in 0u8..=127 {
            let c = byte as char;
            let allowed =
                c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-' | '/');
            let ok = AssetHandle::new("self", &format!("x{c}x")).is_ok();
            assert_eq!(ok, allowed, "{byte:#04x} ({c:?})");
        }
    }

    #[test]
    fn every_ascii_byte_in_a_namespace_is_judged_by_the_rule() {
        for byte in 0u8..=127 {
            let c = byte as char;
            let namespace = format!("x{c}x");
            match AssetHandle::new(&namespace, "id") {
                // a valid namespace is still refused unless it's `self`
                Err(HandleError::UnsupportedNamespace { .. }) => assert!(
                    c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'),
                    "{c:?}"
                ),
                Err(HandleError::InvalidNamespace { .. }) => assert!(
                    !(c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-')),
                    "{c:?}"
                ),
                other => panic!("{c:?}: {other:?}"),
            }
        }
    }

    #[test]
    fn unicode_and_control_characters_are_rejected() {
        for s in [
            "self:caf\u{e9}",
            "self:\u{0441}ube", // cyrillic s
            "self:a\u{200b}b",
            "self:a\0b",
            "self:a\nb",
            "s\u{0435}lf:cube", // cyrillic e
            "SELF:cube",
            "self :cube",
            "self: cube",
            "self:cube ",
        ] {
            assert!(s.parse::<AssetHandle>().is_err(), "{s:?}");
        }
    }

    #[test]
    fn only_the_first_colon_splits() {
        assert!(matches!(
            "self:a:b".parse::<AssetHandle>(),
            Err(HandleError::InvalidId { .. })
        ));
        assert!(matches!(
            "::".parse::<AssetHandle>(),
            Err(HandleError::InvalidNamespace { .. })
        ));
    }

    #[test]
    fn slashes_in_an_id_are_kept_as_they_are() {
        // ids aren't paths: these are odd but valid, and only ever used as
        // keys, never joined onto a directory
        for s in ["self:/", "self://", "self:/a", "self:a/", "self:a//b"] {
            let handle: AssetHandle = s.parse().unwrap();
            assert_eq!(handle.to_string(), s);
        }
    }

    #[test]
    fn a_dot_dot_id_is_rejected() {
        for s in ["self:..", "self:../x", "self:a/../b", "self:."] {
            assert!(s.parse::<AssetHandle>().is_err(), "{s}");
        }
    }

    #[test]
    fn very_long_ids_parse_without_trouble() {
        // there's no length limit on handles: they're map keys, bounded by
        // the manifest they come from
        let id = "a".repeat(1 << 16);
        let handle = AssetHandle::new("self", &id).unwrap();
        assert_eq!(handle.id().len(), 1 << 16);
    }

    #[test]
    fn display_round_trips_and_order_follows_the_text() {
        let mut handles: Vec<AssetHandle> = ["self:b", "self:a/z", "self:a", "self:a-b"]
            .iter()
            .map(|s| s.parse().unwrap())
            .collect();
        handles.sort();
        let sorted: Vec<String> = handles.iter().map(ToString::to_string).collect();
        assert_eq!(sorted, ["self:a", "self:a-b", "self:a/z", "self:b"]);
        for h in &handles {
            assert_eq!(&h.to_string().parse::<AssetHandle>().unwrap(), h);
        }
    }

    #[test]
    fn errors_say_which_rule_broke() {
        assert!(matches!(
            "cube".parse::<AssetHandle>(),
            Err(HandleError::MissingNamespace { .. })
        ));
        assert!(matches!(
            "Self:cube".parse::<AssetHandle>(),
            Err(HandleError::InvalidNamespace { .. })
        ));
        assert!(matches!(
            "mod:cube".parse::<AssetHandle>(),
            Err(HandleError::UnsupportedNamespace { .. })
        ));
        assert!(matches!(
            "self:Cube".parse::<AssetHandle>(),
            Err(HandleError::InvalidId { .. })
        ));
    }
}
