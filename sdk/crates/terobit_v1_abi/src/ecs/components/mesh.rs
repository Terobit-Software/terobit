/// Describes a Host Mesh Component: a built-in primitive shape the HOST
/// builds and renders.
///
/// | bytes          | field                                   |
/// |----------------|-----------------------------------------|
/// | `u32` (LE)     | shape, one of the `MESH_SHAPE_*` consts |
/// | `[f32; 3]`     | size, meaning depends on the shape      |
///
/// Every size the shape uses must be finite and above zero, and the shape must
/// be known, or the HOST rejects the buffer it is in. The entity is drawn with
/// its [`Color`](super::color::Color), or plain white without one.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Mesh {
    /// one of the mesh `SHAPE_*` values
    pub shape: u32,
    /// the shape's sizes, as the shape documents; unused parts 0
    pub size: [f32; 3],
}
/// the component id of [`Mesh`]
pub const MESH_COMPONENT_ID: u32 = 2;

/// A box. `size` is its full width, height and depth.
pub const MESH_SHAPE_CUBOID: u32 = 0;
/// A sphere. `size[0]` is its radius, the rest is ignored.
pub const MESH_SHAPE_SPHERE: u32 = 1;
/// A flat plane facing +Y. `size[0]` is its width (X), `size[2]` its depth
/// (Z), `size[1]` is ignored.
pub const MESH_SHAPE_PLANE: u32 = 2;
