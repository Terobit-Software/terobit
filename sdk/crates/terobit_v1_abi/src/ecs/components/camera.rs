/// Describes a Host Camera Component: a 3D perspective camera that renders
/// from the entity's transform, looking down its -Z.
///
/// | bytes          | field                                     |
/// |----------------|-------------------------------------------|
/// | `f32`          | vertical field of view, in radians        |
/// | `f32`          | near clip distance                        |
/// | `f32`          | far clip distance                         |
///
/// The HOST rejects the buffer it is in unless `0 < fov_y < PI`, `near > 0` and
/// `far > near`, all finite.
///
/// Adding a camera to an entity with no [`Transform`](super::transform::Transform)
/// also gives it an identity one, so it matches queries on `Transform` from
/// then on. Removing the camera leaves the `Transform`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Camera {
    pub fov_y: f32,
    pub near: f32,
    pub far: f32,
}
pub const CAMERA_COMPONENT_ID: u32 = 4;
