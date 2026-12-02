/// Describes a Host Velocity Component: a body's linear velocity in m/s and
/// angular velocity in rad/s around each world axis.
///
/// | offset | bytes      | field              |
/// |--------|------------|--------------------|
/// | 0      | `[f32; 3]` | linear, m/s        |
/// | 12     | `[f32; 3]` | angular, rad/s     |
///
/// Physics writes it after every tick on an entity with a
/// [`RigidBody`](super::body::RigidBody). A value written by the module is
/// the body's velocity from the next tick on, and wakes it; inserting one
/// sets it too. Only dynamic and velocity-kinematic bodies take a new
/// velocity, the others only report theirs.
///
/// The HOST rejects the buffer it is in unless every part is finite, the
/// linear one is at most `MAX_LINEAR_SPEED` (1,000) long and the angular one
/// at most `MAX_ANGULAR_SPEED` (1,000). Physics slows a body that gets faster
/// to those limits, so a value read back can always be written back.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Velocity {
    /// movement, in m/s
    pub linear: [f32; 3],
    /// turning, in rad/s about each axis
    pub angular: [f32; 3],
}
/// the component id of [`Velocity`]
pub const VELOCITY_COMPONENT_ID: u32 = 8;
const _: () = assert!(core::mem::size_of::<Velocity>() == 24);

/// Fastest a body may move, in m/s, as a length.
pub const MAX_LINEAR_SPEED: f32 = 1_000.0;
/// Fastest a body may spin, in rad/s, as a length.
pub const MAX_ANGULAR_SPEED: f32 = 1_000.0;
