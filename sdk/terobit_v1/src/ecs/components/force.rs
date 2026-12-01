use terobit_v1_abi::ecs::components::force::{
    EXTERNAL_FORCE_COMPONENT_ID, EXTERNAL_IMPULSE_COMPONENT_ID, MAX_FORCE, MAX_IMPULSE,
};

use crate::ecs::components::{Component, ComponentId, physics_math::clamp_length};

/// A force in N and a torque in N·m through a dynamic body's center of
/// mass, applied every tick until it is changed or removed.
///
/// Each length is clamped to 1e9, and a non-finite vector becomes zero, so a
/// built value is never rejected.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ExternalForce {
    force: [f32; 3],
    torque: [f32; 3],
}

impl Component for ExternalForce {
    const ID: ComponentId = EXTERNAL_FORCE_COMPONENT_ID;
}

impl ExternalForce {
    /// no force or torque
    pub const ZERO: Self = Self {
        force: [0.0; 3],
        torque: [0.0; 3],
    };

    /// a force in N and torque in N·m, each clamped to `MAX_FORCE` long
    #[must_use]
    pub fn new(force: [f32; 3], torque: [f32; 3]) -> Self {
        Self {
            force: clamp_length(force, MAX_FORCE),
            torque: clamp_length(torque, MAX_FORCE),
        }
    }

    /// Pushing with `force`, no torque.
    #[must_use]
    pub fn force(force: [f32; 3]) -> Self {
        Self::new(force, [0.0; 3])
    }

    /// the force, in N
    #[must_use]
    pub const fn force_vector(&self) -> [f32; 3] {
        self.force
    }

    /// the torque, in N·m
    #[must_use]
    pub const fn torque_vector(&self) -> [f32; 3] {
        self.torque
    }
}

impl Default for ExternalForce {
    fn default() -> Self {
        Self::ZERO
    }
}

/// A one-off push in N·s, and angular push in N·m·s, through a dynamic body's
/// center of mass.
///
/// Applied on the next tick, then set back to zero by physics; insert or write
/// it again to push again. Two writes before a tick push once, with the last.
///
/// Each length is clamped to 1e8, and a non-finite vector becomes zero, so a
/// built value is never rejected.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ExternalImpulse {
    linear: [f32; 3],
    angular: [f32; 3],
}

impl Component for ExternalImpulse {
    const ID: ComponentId = EXTERNAL_IMPULSE_COMPONENT_ID;
}

impl ExternalImpulse {
    /// no push
    pub const ZERO: Self = Self {
        linear: [0.0; 3],
        angular: [0.0; 3],
    };

    /// an impulse in N·s and angular impulse in N·m·s, each clamped to
    /// `MAX_IMPULSE` long
    #[must_use]
    pub fn new(linear: [f32; 3], angular: [f32; 3]) -> Self {
        Self {
            linear: clamp_length(linear, MAX_IMPULSE),
            angular: clamp_length(angular, MAX_IMPULSE),
        }
    }

    /// A push of `linear`, no spin.
    #[must_use]
    pub fn linear(linear: [f32; 3]) -> Self {
        Self::new(linear, [0.0; 3])
    }

    /// the impulse, in N·s
    #[must_use]
    pub const fn linear_impulse(&self) -> [f32; 3] {
        self.linear
    }

    /// the angular impulse, in N·m·s
    #[must_use]
    pub const fn angular_impulse(&self) -> [f32; 3] {
        self.angular
    }

    /// Whether this pushes at all. Physics resets an applied one to zero.
    #[must_use]
    pub fn is_zero(&self) -> bool {
        *self == Self::ZERO
    }
}

impl Default for ExternalImpulse {
    fn default() -> Self {
        Self::ZERO
    }
}
