/// Describes a Host Color Component: the surface color of the entity's
/// [`Mesh`](super::mesh::Mesh).
///
/// | bytes          | field                                       |
/// |----------------|---------------------------------------------|
/// | `[f32; 4]`     | red, green, blue, alpha, in sRGB, 0.0..=1.0 |
///
/// Every channel must be finite and at least zero, or the HOST rejects the
/// buffer it is in. Channels above 1.0 are allowed. Alpha below 1.0 is blended.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Color {
    /// red, green, blue and alpha, each from 0 to 1
    pub rgba: [f32; 4],
}
/// the component id of [`Color`]
pub const COLOR_COMPONENT_ID: u32 = 3;
