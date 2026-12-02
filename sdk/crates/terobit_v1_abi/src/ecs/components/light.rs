/// Describes a Host Directional Light Component: light from far away, like
/// the sun, shining down the entity's -Z. Only its rotation matters.
///
/// | bytes          | field                                     |
/// |----------------|-------------------------------------------|
/// | `[f32; 3]`     | color, red, green, blue in sRGB           |
/// | `f32`          | illuminance, in lux                       |
/// | `u32` (LE)     | shadows, 0 off or 1 on                    |
///
/// The HOST rejects the buffer it is in unless every color channel and the
/// illuminance are finite and at least zero, and shadows is 0 or 1.
///
/// Adding a light to an entity with no [`Transform`](super::transform::Transform)
/// also gives it an identity one, so it matches queries on `Transform` from
/// then on. Removing the light leaves the `Transform`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct DirectionalLight {
    /// red, green and blue, each from 0 to 1
    pub color: [f32; 3],
    /// brightness, in lux
    pub illuminance: f32,
    /// 1 to cast shadows, else 0
    pub shadows: u32,
}
/// the component id of [`DirectionalLight`]
pub const DIRECTIONAL_LIGHT_COMPONENT_ID: u32 = 5;
