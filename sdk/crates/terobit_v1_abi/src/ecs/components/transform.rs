/// Describes a Host Transform Component.
///
/// Composed of a Translation (f32x3), a Rotation (f32x4), and a Scale (f32x3)
/// Rotation is quat, in format x, y, z, w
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
/// the component id of [`Transform`]
pub const TRANSFORM_COMPONENT_ID: u32 = 1;
