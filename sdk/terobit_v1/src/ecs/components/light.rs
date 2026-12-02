use terobit_v1_abi::ecs::components::light::DIRECTIONAL_LIGHT_COMPONENT_ID;

use crate::ecs::components::{Component, ComponentId};

/// Light from far away, like the sun, shining down the entity's -Z. Only the
/// [`Transform`](super::Transform)'s rotation matters.
///
/// The host rejects the buffer it is in unless the color and illuminance are
/// finite and at least zero.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct DirectionalLight {
    /// Red, green, blue in sRGB.
    pub color: [f32; 3],
    /// Brightness in lux. Full daylight is about 10,000.
    pub illuminance: f32,
    shadows: u32,
}

impl Component for DirectionalLight {
    const ID: ComponentId = DIRECTIONAL_LIGHT_COMPONENT_ID;
}

impl DirectionalLight {
    /// White light at 10,000 lux, without shadows.
    pub const DEFAULT: Self = Self {
        color: [1.0, 1.0, 1.0],
        illuminance: 10_000.0,
        shadows: 0,
    };

    /// White light at `illuminance` lux, without shadows.
    #[must_use]
    pub const fn new(illuminance: f32) -> Self {
        Self {
            illuminance,
            ..Self::DEFAULT
        }
    }

    /// Sets the light's color.
    #[must_use]
    pub const fn color(mut self, color: [f32; 3]) -> Self {
        self.color = color;
        self
    }

    /// Turns shadows on or off.
    #[must_use]
    pub fn shadows(mut self, on: bool) -> Self {
        self.shadows = u32::from(on);
        self
    }
}

impl Default for DirectionalLight {
    fn default() -> Self {
        Self::DEFAULT
    }
}
