/// Describes a Host External Force Component: a force in N and a torque in
/// N·m through a dynamic body's center of mass, applied every tick until it
/// is changed or removed.
///
/// | offset | bytes      | field            |
/// |--------|------------|------------------|
/// | 0      | `[f32; 3]` | force, N         |
/// | 12     | `[f32; 3]` | torque, N·m      |
///
/// The HOST rejects the buffer it is in unless every part is finite and each
/// is at most `MAX_FORCE` (1e9) long.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ExternalForce {
    /// the force, in N
    pub force: [f32; 3],
    /// the torque, in N·m
    pub torque: [f32; 3],
}
/// the component id of [`ExternalForce`]
pub const EXTERNAL_FORCE_COMPONENT_ID: u32 = 9;
const _: () = assert!(core::mem::size_of::<ExternalForce>() == 24);

/// Describes a Host External Impulse Component: a one-off push in N·s and
/// angular push in N·m·s through a dynamic body's center of mass.
///
/// | offset | bytes      | field              |
/// |--------|------------|--------------------|
/// | 0      | `[f32; 3]` | linear, N·s        |
/// | 12     | `[f32; 3]` | angular, N·m·s     |
///
/// Applied on the next tick, then set back to zero by physics. Writing it
/// again pushes again; two writes before a tick push once, with the last.
///
/// The HOST rejects the buffer it is in unless every part is finite and each
/// is at most `MAX_IMPULSE` (1e8) long.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ExternalImpulse {
    /// the impulse, in N·s
    pub linear: [f32; 3],
    /// the angular impulse, in N·m·s
    pub angular: [f32; 3],
}
/// the component id of [`ExternalImpulse`]
pub const EXTERNAL_IMPULSE_COMPONENT_ID: u32 = 10;
const _: () = assert!(core::mem::size_of::<ExternalImpulse>() == 24);

/// Largest force (N) or torque (N·m), as a length.
pub const MAX_FORCE: f32 = 1.0e9;
/// Largest impulse (N·s) or angular impulse (N·m·s), as a length.
pub const MAX_IMPULSE: f32 = 1.0e8;
