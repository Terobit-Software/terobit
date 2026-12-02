/// Describes a Host Rigid Body Component: makes the entity a physics body
/// that moves by the entity's [`Transform`](super::transform::Transform) as
/// its world pose. A body with no [`Collider`](super::collider::Collider) has
/// no mass, so nothing moves it.
///
/// | offset | bytes      | field                                             |
/// |--------|------------|---------------------------------------------------|
/// | 0      | `u32` (LE) | kind, one of the `BODY_KIND_*` consts             |
/// | 4      | `f32`      | gravity scale, 1 for normal gravity               |
/// | 8      | `f32`      | linear damping, 0 for none                        |
/// | 12     | `f32`      | angular damping, 0 for none                       |
/// | 16     | `u32` (LE) | locked axes, any of the `LOCK_*` bits             |
/// | 20     | `u32` (LE) | ccd, 0 off or 1 on                                |
/// | 24     | `u32` (LE) | can sleep, 0 or 1                                 |
///
/// The HOST rejects the buffer it is in unless the kind is known, every
/// float is finite, the gravity scale is from `-MAX_GRAVITY_SCALE` to
/// `MAX_GRAVITY_SCALE` (10), each damping is from 0 to `MAX_DAMPING` (100),
/// only `LOCK_*` bits are set, and ccd and can sleep are 0 or 1.
///
/// Physics owns the `Transform` of a dynamic or velocity-kinematic body:
/// writing it teleports the body. A position-kinematic body follows its
/// `Transform`. Scale is ignored. Adding a body to an entity with no
/// `Transform` also gives it an identity one.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct RigidBody {
    /// one of the `BODY_KIND_*` values
    pub kind: u32,
    /// how much of the realm's gravity the body feels
    pub gravity_scale: f32,
    /// how fast its movement slows by itself
    pub linear_damping: f32,
    /// how fast its turning slows by itself
    pub angular_damping: f32,
    /// `LOCK_*` bits for the axes it can't move along or turn about
    pub locked_axes: u32,
    /// 1 to turn on continuous collision detection, else 0
    pub ccd: u32,
    /// 1 if it may sleep once it settles, else 0
    pub can_sleep: u32,
}
/// the component id of [`RigidBody`]
pub const RIGID_BODY_COMPONENT_ID: u32 = 6;
const _: () = assert!(core::mem::size_of::<RigidBody>() == 28);

/// Moved by gravity, contacts, velocity, forces and impulses.
pub const BODY_KIND_DYNAMIC: u32 = 0;
/// Never moves on its own. Writing its `Transform` moves it.
pub const BODY_KIND_FIXED: u32 = 1;
/// Follows its `Transform`, pushing dynamic bodies out of the way.
pub const BODY_KIND_KINEMATIC_POSITION: u32 = 2;
/// Moved by its [`Velocity`](super::velocity::Velocity) only, ignoring
/// gravity, forces and contacts.
pub const BODY_KIND_KINEMATIC_VELOCITY: u32 = 3;

/// No movement along X.
pub const LOCK_TRANSLATION_X: u32 = 1 << 0;
/// No movement along Y.
pub const LOCK_TRANSLATION_Y: u32 = 1 << 1;
/// No movement along Z.
pub const LOCK_TRANSLATION_Z: u32 = 1 << 2;
/// No turning around X.
pub const LOCK_ROTATION_X: u32 = 1 << 3;
/// No turning around Y.
pub const LOCK_ROTATION_Y: u32 = 1 << 4;
/// No turning around Z.
pub const LOCK_ROTATION_Z: u32 = 1 << 5;
/// Every `LOCK_*` bit. Any other bit rejects the buffer.
pub const LOCK_ALL: u32 = (1 << 6) - 1;

/// Largest gravity scale, either way.
pub const MAX_GRAVITY_SCALE: f32 = 10.0;
/// Largest linear or angular damping.
pub const MAX_DAMPING: f32 = 100.0;
