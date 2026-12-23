//! Pins the documented ABI names. Changing one breaks every compiled module.

#[cfg(test)]
mod tests {
    use terobit_abi::{components::builtin::BUILTIN_COMPONENTS, exports::*};

    #[test]
    fn meta_export_matches_the_documented_example() {
        assert_eq!(
            format!("{SYSTEM_FN_PREFIX}move_cubes{SYSTEM_META_FN_SUFFIX}"),
            "__system_move_cubes_meta"
        );
    }

    #[test]
    fn entry_export_matches_the_documented_form() {
        assert_eq!(
            format!("{SYSTEM_FN_PREFIX}move_cubes{SYSTEM_ENTRY_FN_SUFFIX}"),
            "__system_move_cubes_entry"
        );
    }

    #[test]
    fn transform_is_builtin() {
        assert!(BUILTIN_COMPONENTS.contains(&"Transform"));
    }

    /// The metadata format splits on whitespace and needs an uppercase start.
    #[test]
    fn builtin_names_are_valid_component_names() {
        for name in BUILTIN_COMPONENTS {
            assert!(
                name.starts_with(|c: char| c.is_ascii_uppercase()),
                "`{name}`"
            );
            assert!(!name.contains(char::is_whitespace), "`{name}`");
        }
    }
}
