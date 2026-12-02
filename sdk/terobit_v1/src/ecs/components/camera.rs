use terobit_v1_abi::ecs::components::camera::CAMERA_COMPONENT_ID;

use crate::ecs::components::{Component, ComponentId};

/// A 3D perspective camera that renders from the entity's
/// [`Transform`](super::Transform), looking down its -Z.
///
/// The host rejects the buffer it is in unless `0 < fov_y < PI`, `near > 0` and
/// `far > near`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Camera {
    /// Vertical field of view, in radians.
    pub fov_y: f32,
    /// Near clip distance.
    pub near: f32,
    /// Far clip distance.
    pub far: f32,
}

impl Component for Camera {
    const ID: ComponentId = CAMERA_COMPONENT_ID;
}

impl Camera {
    /// 45 degree vertical field of view, clipping at 0.1 and 1000.
    pub const DEFAULT: Self = Self {
        fov_y: core::f32::consts::FRAC_PI_4,
        near: 0.1,
        far: 1000.0,
    };

    /// A camera with a vertical field of view of `fov_y` radians.
    #[must_use]
    pub const fn perspective(fov_y: f32) -> Self {
        Self {
            fov_y,
            ..Self::DEFAULT
        }
    }
}

impl Default for Camera {
    fn default() -> Self {
        Self::DEFAULT
    }
}
