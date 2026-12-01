use terobit_v1_abi::ecs::components::body::{
    BODY_KIND_DYNAMIC, BODY_KIND_FIXED, BODY_KIND_KINEMATIC_POSITION, BODY_KIND_KINEMATIC_VELOCITY,
    LOCK_ROTATION_X, LOCK_ROTATION_Y, LOCK_ROTATION_Z, LOCK_TRANSLATION_X, LOCK_TRANSLATION_Y,
    LOCK_TRANSLATION_Z, MAX_DAMPING, MAX_GRAVITY_SCALE, RIGID_BODY_COMPONENT_ID,
};

use crate::ecs::components::{Component, ComponentId, physics_math::clamp};

/// How a [`RigidBody`] moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyKind {
    /// Moved by gravity, contacts, [`Velocity`](super::Velocity),
    /// [`ExternalForce`](super::ExternalForce) and
    /// [`ExternalImpulse`](super::ExternalImpulse). Physics owns its
    /// [`Transform`](super::Transform): writing it teleports the body.
    Dynamic,
    /// Never moves on its own. Writing its `Transform` moves it.
    Fixed,
    /// Follows its `Transform`, pushing dynamic bodies out of the way.
    KinematicPosition,
    /// Moved by its `Velocity` only. Physics owns its `Transform`.
    KinematicVelocity,
}

/// Makes the entity a physics body at its [`Transform`](super::Transform).
/// Give it a [`Collider`](super::Collider) too, or it has no mass and
/// nothing moves it.
///
/// Build one with [`dynamic`](Self::dynamic), [`fixed`](Self::fixed),
/// [`kinematic_position`](Self::kinematic_position) or
/// [`kinematic_velocity`](Self::kinematic_velocity). Every setter clamps
/// into the range the host accepts, so a built body is never rejected.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct RigidBody {
    kind: u32,
    gravity_scale: f32,
    linear_damping: f32,
    angular_damping: f32,
    locked_axes: u32,
    ccd: u32,
    can_sleep: u32,
}

impl Component for RigidBody {
    const ID: ComponentId = RIGID_BODY_COMPONENT_ID;
}

impl RigidBody {
    /// A body of `kind`: gravity scale 1, no damping, no locked axes, no
    /// CCD, can sleep.
    #[must_use]
    pub const fn new(kind: BodyKind) -> Self {
        let kind = match kind {
            BodyKind::Dynamic => BODY_KIND_DYNAMIC,
            BodyKind::Fixed => BODY_KIND_FIXED,
            BodyKind::KinematicPosition => BODY_KIND_KINEMATIC_POSITION,
            BodyKind::KinematicVelocity => BODY_KIND_KINEMATIC_VELOCITY,
        };
        Self {
            kind,
            gravity_scale: 1.0,
            linear_damping: 0.0,
            angular_damping: 0.0,
            locked_axes: 0,
            ccd: 0,
            can_sleep: 1,
        }
    }

    /// a body moved by forces, contacts and gravity
    #[must_use]
    pub const fn dynamic() -> Self {
        Self::new(BodyKind::Dynamic)
    }

    /// a body that never moves
    #[must_use]
    pub const fn fixed() -> Self {
        Self::new(BodyKind::Fixed)
    }

    /// a body moved by setting its transform
    #[must_use]
    pub const fn kinematic_position() -> Self {
        Self::new(BodyKind::KinematicPosition)
    }

    /// a body moved by setting its velocity
    #[must_use]
    pub const fn kinematic_velocity() -> Self {
        Self::new(BodyKind::KinematicVelocity)
    }

    /// The body's kind. A body read from the host always has a known one;
    /// one built from raw bytes that doesn't reads as dynamic.
    #[must_use]
    pub const fn kind(&self) -> BodyKind {
        match self.kind {
            BODY_KIND_FIXED => BodyKind::Fixed,
            BODY_KIND_KINEMATIC_POSITION => BodyKind::KinematicPosition,
            BODY_KIND_KINEMATIC_VELOCITY => BodyKind::KinematicVelocity,
            _ => BodyKind::Dynamic,
        }
    }

    /// Multiplies the realm's gravity for this body, clamped to
    /// `±MAX_GRAVITY_SCALE` (10). 0 floats, negative falls up. NaN is 1.
    #[must_use]
    pub fn gravity_scale(mut self, scale: f32) -> Self {
        self.gravity_scale = clamp(scale, -MAX_GRAVITY_SCALE, MAX_GRAVITY_SCALE, 1.0);
        self
    }

    /// Slows the body down over time; each is clamped to 0 to `MAX_DAMPING`
    /// (100). NaN is 0.
    #[must_use]
    pub const fn damping(mut self, linear: f32, angular: f32) -> Self {
        self.linear_damping = clamp(linear, 0.0, MAX_DAMPING, 0.0);
        self.angular_damping = clamp(angular, 0.0, MAX_DAMPING, 0.0);
        self
    }

    /// Stops movement along the world axes where `translation` is true.
    #[must_use]
    pub fn lock_translation(mut self, [x, y, z]: [bool; 3]) -> Self {
        self.set_locks(
            [x, y, z],
            [LOCK_TRANSLATION_X, LOCK_TRANSLATION_Y, LOCK_TRANSLATION_Z],
        );
        self
    }

    /// Stops turning around the axes where `rotation` is true.
    #[must_use]
    pub fn lock_rotation(mut self, [x, y, z]: [bool; 3]) -> Self {
        self.set_locks(
            [x, y, z],
            [LOCK_ROTATION_X, LOCK_ROTATION_Y, LOCK_ROTATION_Z],
        );
        self
    }

    fn set_locks(&mut self, locked: [bool; 3], bits: [u32; 3]) {
        for (locked, bit) in locked.into_iter().zip(bits) {
            if locked {
                self.locked_axes |= bit;
            } else {
                self.locked_axes &= !bit;
            }
        }
    }

    /// Continuous collision detection, so a fast body can't pass through
    /// other moving bodies between ticks. Costs more per tick.
    #[must_use]
    pub fn ccd(mut self, on: bool) -> Self {
        self.ccd = u32::from(on);
        self
    }

    /// Whether the body may sleep when at rest. A sleeping body costs almost
    /// nothing until something touches or moves it.
    #[must_use]
    pub fn can_sleep(mut self, on: bool) -> Self {
        self.can_sleep = u32::from(on);
        self
    }
}
