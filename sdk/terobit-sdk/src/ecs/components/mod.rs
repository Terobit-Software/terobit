//! Builtin components owned by the host engine.

use crate::ecs::Component;

/// Position, rotation and scale of an entity, mirroring the host's `Transform`.
///
/// Builtin: the host owns this component and copies it in and out of guest
/// memory, so the field order and types here are part of the ABI.
#[derive(Debug, Clone, Copy, PartialEq)]
#[repr(C)]
pub struct Transform {
    /// Position as `[x, y, z]`.
    pub translation: [f32; 3],
    /// Rotation as a quaternion `[x, y, z, w]`.
    pub rotation: [f32; 4],
    /// Scale as `[x, y, z]`.
    pub scale: [f32; 3],
}

// Implemented by hand: `#[derive(Component)]` rejects builtin names.
impl Component for Transform {
    fn name() -> &'static str {
        "Transform"
    }
}

impl Transform {
    /// No translation, no rotation, a scale of one.
    pub const IDENTITY: Self = todo!();

    /// A transform at `(x, y, z)` with no rotation and a scale of one.
    pub fn from_xyz(x: f32, y: f32, z: f32) -> Self {
        todo!()
    }

    /// A transform at `translation` with no rotation and a scale of one.
    pub fn from_translation(translation: [f32; 3]) -> Self {
        todo!()
    }

    /// A transform with `rotation` at the origin and a scale of one.
    pub fn from_rotation(rotation: [f32; 4]) -> Self {
        todo!()
    }

    /// A transform with `scale` at the origin and no rotation.
    pub fn from_scale(scale: [f32; 3]) -> Self {
        todo!()
    }

    /// Returns this transform moved to `translation`.
    pub fn with_translation(self, translation: [f32; 3]) -> Self {
        todo!()
    }

    /// Returns this transform with its rotation replaced by `rotation`.
    pub fn with_rotation(self, rotation: [f32; 4]) -> Self {
        todo!()
    }

    /// Returns this transform with its scale replaced by `scale`.
    pub fn with_scale(self, scale: [f32; 3]) -> Self {
        todo!()
    }
}

impl Default for Transform {
    fn default() -> Self {
        todo!()
    }
}
