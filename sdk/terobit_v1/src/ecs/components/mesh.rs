use terobit_v1_abi::ecs::components::mesh::{
    MESH_COMPONENT_ID, MESH_SHAPE_CUBOID, MESH_SHAPE_PLANE, MESH_SHAPE_SPHERE,
};

use crate::ecs::components::{Component, ComponentId};

/// A built-in shape the host renders at the entity's [`Transform`](super::Transform),
/// in its [`Color`](super::Color) or plain white.
///
/// Build one with [`cuboid`](Self::cuboid), [`cube`](Self::cube),
/// [`sphere`](Self::sphere) or [`plane`](Self::plane). Sizes must be finite and
/// above zero, or the host rejects the buffer it is in.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Mesh {
    shape: u32,
    size: [f32; 3],
}

impl Component for Mesh {
    const ID: ComponentId = MESH_COMPONENT_ID;
}

impl Mesh {
    /// A box `size` wide, high and deep, centered on the entity.
    #[must_use]
    pub const fn cuboid(size: [f32; 3]) -> Self {
        Self {
            shape: MESH_SHAPE_CUBOID,
            size,
        }
    }

    /// A cube with sides `size` long, centered on the entity.
    #[must_use]
    pub const fn cube(size: f32) -> Self {
        Self::cuboid([size; 3])
    }

    /// A sphere of `radius`, centered on the entity.
    #[must_use]
    pub const fn sphere(radius: f32) -> Self {
        Self {
            shape: MESH_SHAPE_SPHERE,
            size: [radius, 0.0, 0.0],
        }
    }

    /// A flat plane facing +Y, `width` along X and `depth` along Z.
    #[must_use]
    pub const fn plane(width: f32, depth: f32) -> Self {
        Self {
            shape: MESH_SHAPE_PLANE,
            size: [width, 0.0, depth],
        }
    }
}
