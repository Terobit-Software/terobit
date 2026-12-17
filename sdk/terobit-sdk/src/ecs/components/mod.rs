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
    #[must_use]
    pub fn from_xyz(_x: f32, _y: f32, _z: f32) -> Self {
        todo!()
    }

    /// A transform at `translation` with no rotation and a scale of one.
    #[must_use]
    pub fn from_translation(_translation: [f32; 3]) -> Self {
        todo!()
    }

    /// A transform with `rotation` at the origin and a scale of one.
    #[must_use]
    pub fn from_rotation(_rotation: [f32; 4]) -> Self {
        todo!()
    }

    /// A transform with `scale` at the origin and no rotation.
    #[must_use]
    pub fn from_scale(_scale: [f32; 3]) -> Self {
        todo!()
    }

    /// Returns this transform moved to `translation`.
    #[must_use]
    pub fn with_translation(self, _translation: [f32; 3]) -> Self {
        todo!()
    }

    /// Returns this transform with its rotation replaced by `rotation`.
    #[must_use]
    pub fn with_rotation(self, _rotation: [f32; 4]) -> Self {
        todo!()
    }

    /// Returns this transform with its scale replaced by `scale`.
    #[must_use]
    pub fn with_scale(self, _scale: [f32; 3]) -> Self {
        todo!()
    }
}

impl Default for Transform {
    fn default() -> Self {
        todo!()
    }
}
