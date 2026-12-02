use crate::ecs::components::{Component, ComponentId};

/// Position, rotation and scale of an entity.
///
/// `#[repr(C)]` and `Pod` so it can be copied to and from host memory as raw
/// bytes (40 bytes, no padding). Rotation is a quaternion in `[x, y, z, w]`
/// order.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Transform {
    /// position, in meters
    pub translation: [f32; 3],
    /// rotation as a quaternion, x, y, z, w
    pub rotation: [f32; 4],
    /// scale along each axis
    pub scale: [f32; 3],
}

impl Component for Transform {
    const ID: ComponentId = terobit_v1_abi::ecs::components::transform::TRANSFORM_COMPONENT_ID;
}

impl Transform {
    /// at the origin, unrotated, at scale 1
    pub const IDENTITY: Self = Self {
        translation: [0.0, 0.0, 0.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    };

    /// the identity transform
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// moves it to `translation`
    #[must_use]
    pub const fn translation(mut self, translation: [f32; 3]) -> Self {
        self.translation = translation;
        self
    }

    /// turns it to `rotation`, a quaternion x, y, z, w
    #[must_use]
    pub const fn rotation(mut self, rotation: [f32; 4]) -> Self {
        self.rotation = rotation;
        self
    }

    /// scales it by `scale`
    #[must_use]
    pub const fn scale(mut self, scale: [f32; 3]) -> Self {
        self.scale = scale;
        self
    }
}

impl Default for Transform {
    fn default() -> Self {
        Self::IDENTITY
    }
}
