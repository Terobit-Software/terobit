/// Describes a Host Collider Component: a collision shape centered on the
/// entity.
///
/// On an entity with a [`RigidBody`](super::body::RigidBody) it is part of that
/// body and gives it mass; without one it is a fixed collider at the entity's
/// [`Transform`](super::transform::Transform).
///
/// | offset | bytes      | field                                             |
/// |--------|------------|---------------------------------------------------|
/// | 0      | `u32` (LE) | shape, one of the `COLLIDER_SHAPE_*` consts       |
/// | 4      | `[f32; 3]` | size, meaning depends on the shape                |
/// | 16     | `f32`      | density in kg/m³, sets the body's mass            |
/// | 20     | `f32`      | friction, 0 for ice                               |
/// | 24     | `f32`      | restitution (bounciness), 0 to 1                  |
/// | 28     | `u32` (LE) | sensor, 0 or 1: detects overlaps, never pushes    |
/// | 32     | `u32` (LE) | memberships, the groups this collider is in       |
/// | 36     | `u32` (LE) | filter, the groups it touches                     |
/// | 40     | `u32` (LE) | `report_events`, 0 or 1: send contact notices       |
///
/// Every size is a radius, half extent or half height in meters, from
/// `MIN_SHAPE_SIZE` (0.01) to `MAX_SHAPE_SIZE` (1,000). Size parts a shape
/// doesn't use must be 0. Two colliders touch when each one's memberships
/// share a bit with the other's filter.
///
/// With `report_events` 1, the module that owns this entity gets a contact
/// notice (see [`ContactNotices`](crate::notices::ContactNotices)) each time
/// this collider starts or stops touching another one, sensors included.
/// Off, it gets none for this collider, though the other collider's module
/// still may for its own.
///
/// The HOST rejects the buffer it is in unless the shape is known, every
/// size it uses is in range and the rest are 0, every float is finite, the
/// density is from `MIN_DENSITY` (0.001) to `MAX_DENSITY` (100,000), the
/// friction is from 0 to `MAX_FRICTION` (10), the restitution is from 0 to
/// 1, and sensor and `report_events` are 0 or 1. Scale on the `Transform` is
/// ignored: this sets the size. Adding a collider to an entity with no
/// `Transform` also gives it an identity one.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Collider {
    /// one of the `SHAPE_*` values
    pub shape: u32,
    /// the shape's sizes, as the shape documents; unused parts 0
    pub size: [f32; 3],
    /// mass per cubic meter
    pub density: f32,
    /// how much it resists sliding
    pub friction: f32,
    /// how much it bounces, from 0 to 1
    pub restitution: f32,
    /// 1 if it only detects overlaps, else 0
    pub sensor: u32,
    /// the collision groups it is in, one bit per group
    pub memberships: u32,
    /// the collision groups it interacts with, one bit per group
    pub filter: u32,
    /// 1 to report its contacts as events, else 0
    pub report_events: u32,
}
/// the component id of [`Collider`]
pub const COLLIDER_COMPONENT_ID: u32 = 7;
const _: () = assert!(core::mem::size_of::<Collider>() == 44);

/// A box. `size` is its half extents along X, Y and Z.
pub const COLLIDER_SHAPE_CUBOID: u32 = 0;
/// A sphere. `size[0]` is its radius.
pub const COLLIDER_SHAPE_SPHERE: u32 = 1;
/// A capsule along Y. `size[0]` is half the height of its straight part,
/// not counting the caps, `size[1]` its radius.
pub const COLLIDER_SHAPE_CAPSULE: u32 = 2;
/// A cylinder along Y. `size[0]` is half its height, `size[1]` its radius.
pub const COLLIDER_SHAPE_CYLINDER: u32 = 3;

/// Smallest radius, half extent or half height, in meters.
pub const MIN_SHAPE_SIZE: f32 = 0.01;
/// Largest radius, half extent or half height, in meters.
pub const MAX_SHAPE_SIZE: f32 = 1_000.0;
/// Smallest density, in kg/m³.
pub const MIN_DENSITY: f32 = 0.001;
/// Largest density, in kg/m³.
pub const MAX_DENSITY: f32 = 100_000.0;
/// Density when none is set, in kg/m³.
pub const DEFAULT_DENSITY: f32 = 1.0;
/// Largest friction.
pub const MAX_FRICTION: f32 = 10.0;
/// Friction when none is set.
pub const DEFAULT_FRICTION: f32 = 0.5;
/// Largest restitution: an impact keeps all its energy.
pub const MAX_RESTITUTION: f32 = 1.0;
