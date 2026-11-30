use terobit_v1_abi::ecs::components::color::COLOR_COMPONENT_ID;

use crate::ecs::components::{Component, ComponentId};

/// The surface color of the entity's [`Mesh`](super::Mesh), in sRGB.
///
/// Channels are usually 0.0..=1.0; they must be finite and at least zero, or
/// the host rejects the buffer it is in. Alpha below 1.0 is blended.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Color {
    pub rgba: [f32; 4],
}

impl Component for Color {
    const ID: ComponentId = COLOR_COMPONENT_ID;
}

impl Color {
    pub const WHITE: Self = Self::rgb(1.0, 1.0, 1.0);
    pub const BLACK: Self = Self::rgb(0.0, 0.0, 0.0);

    /// An opaque color.
    pub const fn rgb(red: f32, green: f32, blue: f32) -> Self {
        Self::rgba(red, green, blue, 1.0)
    }

    /// A color with `alpha` opacity.
    pub const fn rgba(red: f32, green: f32, blue: f32, alpha: f32) -> Self {
        Self {
            rgba: [red, green, blue, alpha],
        }
    }
}
