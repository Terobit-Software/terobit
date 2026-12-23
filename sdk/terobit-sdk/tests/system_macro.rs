//! Checks the real output of `#[system]` and `#[derive(Component)]` against the
//! metadata format documented in `terobit-sdk-macros`.
#![allow(dead_code, missing_docs, non_snake_case)]
#![allow(clippy::missing_const_for_fn, clippy::needless_pass_by_value)]

use terobit_sdk::prelude::*;

#[derive(Component)]
struct Health {
    value: f32,
}

/// 16 bytes, aligned to 8.
#[derive(Component)]
struct Padded {
    big: u64,
    small: u8,
}

#[derive(Component)]
struct Marker;

#[system]
fn no_params() {}

#[system]
fn move_cubes(cubes: Query<(&mut Transform, &Health)>, others: Query<&mut Padded>) {}

#[system]
fn zero_sized(q: Query<&Marker>) {}

#[system]
fn MixedCase() {}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(meta: &str) -> Vec<&str> {
        meta.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect()
    }

    fn components(meta: &str) -> Vec<&str> {
        lines(meta)
            .into_iter()
            .filter(|l| l.starts_with("component "))
            .collect()
    }

    #[test]
    fn no_params_is_just_the_header() {
        assert_eq!(
            lines(__SYSTEM_NO_PARAMS_META_CONST),
            ["abiv 1", "system no_params"]
        );
    }

    #[test]
    fn queries_match_the_signature() {
        let without_components: Vec<&str> = lines(__SYSTEM_MOVE_CUBES_META_CONST)
            .into_iter()
            .filter(|l| !l.starts_with("component "))
            .collect();
        assert_eq!(
            without_components,
            [
                "abiv 1",
                "system move_cubes",
                "query 0",
                "write builtin Transform",
                "read custom Health",
                "endquery",
                "query 1",
                "write custom Padded",
                "endquery",
            ]
        );
    }

    #[test]
    fn components_have_their_real_size_and_alignment() {
        assert_eq!(
            components(__SYSTEM_MOVE_CUBES_META_CONST),
            ["component Health 4 4", "component Padded 16 8"]
        );
    }

    #[test]
    fn zero_sized_components_are_defined() {
        assert_eq!(
            components(__SYSTEM_ZERO_SIZED_META_CONST),
            ["component Marker 0 1"]
        );
    }

    /// The low half is the length. The pointer half only fits on wasm32.
    #[test]
    fn meta_export_packs_the_length() {
        let length = __system_move_cubes_meta() & 0xffff_ffff;
        assert_eq!(length, __SYSTEM_MOVE_CUBES_META_CONST.len() as u64);
    }

    /// Exports use the lowercase name, the metadata static the uppercase one.
    #[test]
    fn exports_follow_the_documented_casing() {
        let _: extern "C" fn() -> u64 = __system_mixedcase_meta;
        let _: extern "C" fn() = __system_mixedcase_entry;
        assert!(__SYSTEM_MIXEDCASE_META_CONST.contains("system MixedCase"));
    }

    #[test]
    fn derived_component_uses_the_struct_name() {
        assert_eq!(Health::name(), "Health");
        assert_eq!(Padded::name(), "Padded");
    }
}
