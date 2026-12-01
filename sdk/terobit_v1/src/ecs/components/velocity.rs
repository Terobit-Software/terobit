use terobit_v1_abi::ecs::components::velocity::{
    MAX_ANGULAR_SPEED, MAX_LINEAR_SPEED, VELOCITY_COMPONENT_ID,
};

use crate::ecs::components::{Component, ComponentId, physics_math::clamp_length};

/// A body's velocity: linear in m/s, angular in rad/s around each world axis.
///
/// Physics writes it after every tick on an entity with a
/// [`RigidBody`](super::RigidBody), so a [`Read`](crate::ecs::Read) query
/// sees where bodies are heading. Writing one, or inserting one, sets the
/// body's velocity from the next tick on and wakes it. Only dynamic and
/// velocity-kinematic bodies take it; the others only report theirs.
///
/// Lengths are clamped to 1,000 m/s and 1,000 rad/s, and a non-finite
/// vector becomes zero, so a built value is never rejected.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Velocity {
    linear: [f32; 3],
    angular: [f32; 3],
}

impl Component for Velocity {
    const ID: ComponentId = VELOCITY_COMPONENT_ID;
}

impl Velocity {
    /// not moving or turning
    pub const ZERO: Self = Self {
        linear: [0.0; 3],
        angular: [0.0; 3],
    };

    /// moving at `linear` m/s and turning at `angular` rad/s, each clamped to
    /// its max speed
    #[must_use]
    pub fn new(linear: [f32; 3], angular: [f32; 3]) -> Self {
        Self {
            linear: clamp_length(linear, MAX_LINEAR_SPEED),
            angular: clamp_length(angular, MAX_ANGULAR_SPEED),
        }
    }

    /// Moving at `linear`, not spinning.
    #[must_use]
    pub fn linear(linear: [f32; 3]) -> Self {
        Self::new(linear, [0.0; 3])
    }

    /// movement, in m/s
    #[must_use]
    pub const fn linear_velocity(&self) -> [f32; 3] {
        self.linear
    }

    /// turning, in rad/s about each axis
    #[must_use]
    pub const fn angular_velocity(&self) -> [f32; 3] {
        self.angular
    }

    /// sets the movement, clamped to `MAX_LINEAR_SPEED`
    pub fn set_linear(&mut self, linear: [f32; 3]) {
        self.linear = clamp_length(linear, MAX_LINEAR_SPEED);
    }

    /// sets the turning, clamped to `MAX_ANGULAR_SPEED`
    pub fn set_angular(&mut self, angular: [f32; 3]) {
        self.angular = clamp_length(angular, MAX_ANGULAR_SPEED);
    }
}

impl Default for Velocity {
    fn default() -> Self {
        Self::ZERO
    }
}
