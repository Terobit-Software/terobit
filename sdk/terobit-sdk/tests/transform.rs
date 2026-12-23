//! Checks the documented behavior and layout of the builtin `Transform`.
//!
//! `Transform::IDENTITY` has no test yet: while it is `todo!()`, naming it
//! would stop this whole file from compiling.

#[cfg(test)]
mod tests {
    use std::mem::{align_of, offset_of, size_of};

    use terobit_sdk::prelude::*;

    const NO_ROTATION: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
    const QUARTER_TURN: [f32; 4] = [0.0, 0.6, 0.0, 0.8];

    fn transform(translation: [f32; 3], rotation: [f32; 4], scale: [f32; 3]) -> Transform {
        Transform {
            translation,
            rotation,
            scale,
        }
    }

    // Layout, which is part of the ABI

    #[test]
    fn layout_is_ten_packed_floats() {
        assert_eq!(size_of::<Transform>(), 40);
        assert_eq!(align_of::<Transform>(), 4);
        assert_eq!(offset_of!(Transform, translation), 0);
        assert_eq!(offset_of!(Transform, rotation), 12);
        assert_eq!(offset_of!(Transform, scale), 28);
    }

    #[test]
    fn name_is_a_builtin_component() {
        assert_eq!(Transform::name(), "Transform");
        assert!(terobit_abi::components::builtin::BUILTIN_COMPONENTS.contains(&Transform::name()));
    }

    // Constructors

    #[test]
    fn from_xyz_sets_only_translation() {
        assert_eq!(
            Transform::from_xyz(1.0, 2.0, 3.0),
            transform([1.0, 2.0, 3.0], NO_ROTATION, [1.0; 3])
        );
    }

    #[test]
    fn from_translation_sets_only_translation() {
        assert_eq!(
            Transform::from_translation([1.0, 2.0, 3.0]),
            transform([1.0, 2.0, 3.0], NO_ROTATION, [1.0; 3])
        );
    }

    #[test]
    fn from_rotation_sets_only_rotation() {
        assert_eq!(
            Transform::from_rotation(QUARTER_TURN),
            transform([0.0; 3], QUARTER_TURN, [1.0; 3])
        );
    }

    #[test]
    fn from_scale_sets_only_scale() {
        assert_eq!(
            Transform::from_scale([2.0, 3.0, 4.0]),
            transform([0.0; 3], NO_ROTATION, [2.0, 3.0, 4.0])
        );
    }

    // Builders

    #[test]
    fn with_translation_keeps_the_rest() {
        let t = transform([9.0; 3], QUARTER_TURN, [2.0; 3]);
        assert_eq!(
            t.with_translation([1.0, 2.0, 3.0]),
            transform([1.0, 2.0, 3.0], QUARTER_TURN, [2.0; 3])
        );
    }

    #[test]
    fn with_rotation_keeps_the_rest() {
        let t = transform([9.0; 3], NO_ROTATION, [2.0; 3]);
        assert_eq!(
            t.with_rotation(QUARTER_TURN),
            transform([9.0; 3], QUARTER_TURN, [2.0; 3])
        );
    }

    #[test]
    fn with_scale_keeps_the_rest() {
        let t = transform([9.0; 3], QUARTER_TURN, [2.0; 3]);
        assert_eq!(
            t.with_scale([1.0, 2.0, 3.0]),
            transform([9.0; 3], QUARTER_TURN, [1.0, 2.0, 3.0])
        );
    }
}
