//! the host-side physics components. step 3's ABI decode will insert these;
//! host code and tests can insert them now.
//!
//! every value is checked when a component is built, and the fields are
//! private, so an invalid one can't exist and rapier is never handed one. the
//! sync trusts them

use bevy_ecs::component::Component;
use bevy_transform::components::Transform;
use runtime_consts::physics::{
    DEFAULT_DENSITY, DEFAULT_FRICTION, MAX_ANGULAR_SPEED, MAX_DAMPING, MAX_DENSITY, MAX_FORCE,
    MAX_FRICTION, MAX_GRAVITY_SCALE, MAX_IMPULSE, MAX_LINEAR_SPEED, MAX_RESTITUTION,
    MAX_SHAPE_SIZE, MIN_DENSITY, MIN_SHAPE_SIZE,
};
use snafu::{Snafu, ensure};

/// a physics component value that isn't allowed
#[derive(Debug, Snafu, PartialEq)]
#[snafu(visibility(pub(crate)))]
pub enum PhysicsValueError {
    /// `field` is `value`, but it must be a finite number
    #[snafu(display("`{field}` is {value}, but it must be a finite number"))]
    NotFinite {
        /// the field involved
        field: &'static str,
        /// the rejected value
        value: f32,
    },

    /// `field` is `value`, but it must be from `min` to `max`
    #[snafu(display("`{field}` is {value}, but it must be from {min} to {max}"))]
    OutOfRange {
        /// the field involved
        field: &'static str,
        /// the rejected value
        value: f32,
        /// the smallest allowed
        min: f32,
        /// the largest allowed
        max: f32,
    },

    /// `field` is `magnitude` long, but it must be at most `max`
    #[snafu(display("`{field}` is {magnitude} long, but it must be at most {max}"))]
    TooLong {
        /// the field involved
        field: &'static str,
        /// the magnitude given
        magnitude: f32,
        /// the largest allowed
        max: f32,
    },
}

/// `value` if it is finite and in `min..=max`
fn check(field: &'static str, value: f32, min: f32, max: f32) -> Result<f32, PhysicsValueError> {
    ensure!(value.is_finite(), NotFiniteSnafu { field, value });
    ensure!(
        (min..=max).contains(&value),
        OutOfRangeSnafu {
            field,
            value,
            min,
            max
        }
    );
    Ok(value)
}

/// `value` if every part is finite and its length is at most `max`. a length
/// too large for f32 is infinite, so it fails too
fn check_vector(
    field: &'static str,
    value: [f32; 3],
    max: f32,
) -> Result<[f32; 3], PhysicsValueError> {
    for part in value {
        ensure!(part.is_finite(), NotFiniteSnafu { field, value: part });
    }
    let magnitude = length(value);
    ensure!(
        magnitude <= max,
        TooLongSnafu {
            field,
            magnitude,
            max
        }
    );
    Ok(value)
}

pub fn length([x, y, z]: [f32; 3]) -> f32 {
    f32::mul_add(z, z, f32::mul_add(y, y, x * x)).sqrt()
}

fn shape_size(field: &'static str, value: f32) -> Result<f32, PhysicsValueError> {
    check(field, value, MIN_SHAPE_SIZE, MAX_SHAPE_SIZE)
}

/// how a body moves
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BodyKind {
    /// moved by gravity, contacts and (from step 3) forces. physics owns its
    /// `Transform`: writing it teleports the body
    Dynamic,
    /// never moves on its own. writing its `Transform` moves it
    Fixed,
    /// moved by writing its `Transform`; physics follows it and pushes
    /// dynamic bodies out of the way
    KinematicPosition,
    /// moved by its velocity (from step 3), ignoring forces and contacts.
    /// physics owns its `Transform` like a dynamic body's
    KinematicVelocity,
}

impl BodyKind {
    /// whether physics writes this body's `Transform` after each tick, so a
    /// write from anything else is a teleport
    #[must_use]
    pub const fn physics_owns_transform(self) -> bool {
        matches!(self, Self::Dynamic | Self::KinematicVelocity)
    }
}

/// axes a body can't move along or turn around. every combination is valid
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct LockedAxes {
    /// no movement along x, y, z
    pub translation: [bool; 3],
    /// no turning around x, y, z
    pub rotation: [bool; 3],
}

/// a rigid body. physics uses the entity's `Transform` as its world pose, so
/// it should have no parent; scale is ignored. a body with no
/// [`PhysicsCollider`] has no mass and no contacts
#[derive(Component, Debug, Clone, Copy, PartialEq)]
#[require(Transform)]
pub struct PhysicsBody {
    kind: BodyKind,
    gravity_scale: f32,
    linear_damping: f32,
    angular_damping: f32,
    locked_axes: LockedAxes,
    ccd: bool,
    can_sleep: bool,
}

impl PhysicsBody {
    /// a body of `kind` with the defaults: gravity scale 1, no damping, no
    /// locked axes, no CCD, can sleep
    #[must_use]
    pub fn new(kind: BodyKind) -> Self {
        Self {
            kind,
            gravity_scale: 1.0,
            linear_damping: 0.0,
            angular_damping: 0.0,
            locked_axes: LockedAxes::default(),
            ccd: false,
            can_sleep: true,
        }
    }

    /// a body moved by forces, contacts and gravity
    #[must_use]
    pub fn dynamic() -> Self {
        Self::new(BodyKind::Dynamic)
    }

    /// a body that never moves
    #[must_use]
    pub fn fixed() -> Self {
        Self::new(BodyKind::Fixed)
    }

    /// a body moved by setting its transform; it pushes dynamic bodies but
    /// nothing pushes it
    #[must_use]
    pub fn kinematic_position() -> Self {
        Self::new(BodyKind::KinematicPosition)
    }

    /// a body moved by setting its velocity; it pushes dynamic bodies but
    /// nothing pushes it
    #[must_use]
    pub fn kinematic_velocity() -> Self {
        Self::new(BodyKind::KinematicVelocity)
    }

    /// multiplies the realm's gravity for this body, from
    /// `-MAX_GRAVITY_SCALE` to `MAX_GRAVITY_SCALE`. 0 floats, negative falls up
    ///
    /// # Errors
    ///
    /// Returns a [`PhysicsValueError`] saying what failed.
    pub fn with_gravity_scale(mut self, scale: f32) -> Result<Self, PhysicsValueError> {
        self.gravity_scale = check(
            "gravity_scale",
            scale,
            -MAX_GRAVITY_SCALE,
            MAX_GRAVITY_SCALE,
        )?;
        Ok(self)
    }

    /// slows the body down over time, each from 0 to `MAX_DAMPING`
    ///
    /// # Errors
    ///
    /// Returns a [`PhysicsValueError`] saying what failed.
    pub fn with_damping(mut self, linear: f32, angular: f32) -> Result<Self, PhysicsValueError> {
        self.linear_damping = check("linear_damping", linear, 0.0, MAX_DAMPING)?;
        self.angular_damping = check("angular_damping", angular, 0.0, MAX_DAMPING)?;
        Ok(self)
    }

    /// stops the body moving along or turning about the given axes
    #[must_use]
    pub const fn with_locked_axes(mut self, locked_axes: LockedAxes) -> Self {
        self.locked_axes = locked_axes;
        self
    }

    /// continuous collision detection, so a fast body can't pass through
    /// other moving bodies between ticks. costs more per tick
    #[must_use]
    pub const fn with_ccd(mut self, ccd: bool) -> Self {
        self.ccd = ccd;
        self
    }

    /// whether the body may sleep when at rest. a sleeping body costs almost
    /// nothing until something touches or moves it
    #[must_use]
    pub const fn with_can_sleep(mut self, can_sleep: bool) -> Self {
        self.can_sleep = can_sleep;
        self
    }

    /// how the body moves
    #[must_use]
    pub const fn kind(&self) -> BodyKind {
        self.kind
    }

    /// how much of the realm's gravity the body feels
    #[must_use]
    pub const fn gravity_scale(&self) -> f32 {
        self.gravity_scale
    }

    /// how fast the body's movement slows by itself
    #[must_use]
    pub const fn linear_damping(&self) -> f32 {
        self.linear_damping
    }

    /// how fast the body's turning slows by itself
    #[must_use]
    pub const fn angular_damping(&self) -> f32 {
        self.angular_damping
    }

    /// the axes the body can't move along or turn about
    #[must_use]
    pub const fn locked_axes(&self) -> LockedAxes {
        self.locked_axes
    }

    /// whether continuous collision detection is on, so fast bodies don't pass
    /// through thin ones
    #[must_use]
    pub const fn ccd(&self) -> bool {
        self.ccd
    }

    /// whether the body may sleep once it settles
    #[must_use]
    pub const fn can_sleep(&self) -> bool {
        self.can_sleep
    }
}

/// a collider's shape, centered on its entity. every size is a radius, half
/// extent or half height in meters, from `MIN_SHAPE_SIZE` to `MAX_SHAPE_SIZE`
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ColliderShape {
    /// a box
    Cuboid {
        /// half the box's size along x, y and z
        half_extents: [f32; 3],
    },
    /// a ball
    Sphere {
        /// the ball's radius
        radius: f32,
    },
    /// along the y axis. `half_height` is half the straight part, not
    /// counting the caps
    Capsule {
        /// half the length of the straight part
        half_height: f32,
        /// the radius of the body and caps
        radius: f32,
    },
    /// along the y axis
    Cylinder {
        /// half the cylinder's height
        half_height: f32,
        /// the cylinder's radius
        radius: f32,
    },
}

/// which colliders touch. two colliders interact when each one's
/// `memberships` shares a bit with the other's `filter`. every value is valid
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CollisionGroups {
    /// the groups this collider is in, one bit per group
    pub memberships: u32,
    /// the groups this collider interacts with, one bit per group
    pub filter: u32,
}

impl Default for CollisionGroups {
    /// in every group, touching every group
    fn default() -> Self {
        Self {
            memberships: u32::MAX,
            filter: u32::MAX,
        }
    }
}

/// a collision shape. on an entity with a [`PhysicsBody`] it is part of that
/// body; without one it is a fixed collider at the entity's `Transform`.
/// scale is ignored: the shape's sizes are its size
#[derive(Component, Debug, Clone, Copy, PartialEq)]
#[require(Transform)]
pub struct PhysicsCollider {
    shape: ColliderShape,
    density: f32,
    friction: f32,
    restitution: f32,
    sensor: bool,
    groups: CollisionGroups,
    report_events: bool,
}

impl PhysicsCollider {
    fn new(shape: ColliderShape) -> Self {
        Self {
            shape,
            density: DEFAULT_DENSITY,
            friction: DEFAULT_FRICTION,
            restitution: 0.0,
            sensor: false,
            groups: CollisionGroups::default(),
            report_events: false,
        }
    }

    /// a box with these half extents
    ///
    /// # Errors
    ///
    /// Returns a [`PhysicsValueError`] saying what failed.
    pub fn cuboid(hx: f32, hy: f32, hz: f32) -> Result<Self, PhysicsValueError> {
        let half_extents = [
            shape_size("half_extents.x", hx)?,
            shape_size("half_extents.y", hy)?,
            shape_size("half_extents.z", hz)?,
        ];
        Ok(Self::new(ColliderShape::Cuboid { half_extents }))
    }

    /// a ball with this radius
    ///
    /// # Errors
    ///
    /// Returns a [`PhysicsValueError`] if `radius` is not a finite size from
    /// `MIN_SHAPE_SIZE` to `MAX_SHAPE_SIZE`.
    pub fn sphere(radius: f32) -> Result<Self, PhysicsValueError> {
        let radius = shape_size("radius", radius)?;
        Ok(Self::new(ColliderShape::Sphere { radius }))
    }

    /// a capsule along y: a cylinder of `half_height` with half spheres of
    /// `radius` on each end
    ///
    /// # Errors
    ///
    /// Returns a [`PhysicsValueError`] saying what failed.
    pub fn capsule(half_height: f32, radius: f32) -> Result<Self, PhysicsValueError> {
        let half_height = shape_size("half_height", half_height)?;
        let radius = shape_size("radius", radius)?;
        Ok(Self::new(ColliderShape::Capsule {
            half_height,
            radius,
        }))
    }

    /// a cylinder along y
    ///
    /// # Errors
    ///
    /// Returns a [`PhysicsValueError`] saying what failed.
    pub fn cylinder(half_height: f32, radius: f32) -> Result<Self, PhysicsValueError> {
        let half_height = shape_size("half_height", half_height)?;
        let radius = shape_size("radius", radius)?;
        Ok(Self::new(ColliderShape::Cylinder {
            half_height,
            radius,
        }))
    }

    /// kg/m³, from `MIN_DENSITY` to `MAX_DENSITY`. sets the body's mass
    ///
    /// # Errors
    ///
    /// Returns a [`PhysicsValueError`] saying what failed.
    pub fn with_density(mut self, density: f32) -> Result<Self, PhysicsValueError> {
        self.density = check("density", density, MIN_DENSITY, MAX_DENSITY)?;
        Ok(self)
    }

    /// from 0 (ice) to `MAX_FRICTION`
    ///
    /// # Errors
    ///
    /// Returns a [`PhysicsValueError`] saying what failed.
    pub fn with_friction(mut self, friction: f32) -> Result<Self, PhysicsValueError> {
        self.friction = check("friction", friction, 0.0, MAX_FRICTION)?;
        Ok(self)
    }

    /// bounciness, from 0 (none) to `MAX_RESTITUTION` (keeps all its energy)
    ///
    /// # Errors
    ///
    /// Returns a [`PhysicsValueError`] saying what failed.
    pub fn with_restitution(mut self, restitution: f32) -> Result<Self, PhysicsValueError> {
        self.restitution = check("restitution", restitution, 0.0, MAX_RESTITUTION)?;
        Ok(self)
    }

    /// a sensor detects overlaps but never pushes anything
    #[must_use]
    pub const fn with_sensor(mut self, sensor: bool) -> Self {
        self.sensor = sensor;
        self
    }

    /// sets which colliders this one interacts with
    #[must_use]
    pub const fn with_groups(mut self, groups: CollisionGroups) -> Self {
        self.groups = groups;
        self
    }

    /// whether starting and stopping touching another collider (sensor or
    /// not) is collected into [`PhysicsWorld::contact_events`](crate::PhysicsWorld::contact_events).
    /// off by default: rapier only tracks events for colliders that ask
    #[must_use]
    pub const fn with_report_events(mut self, report_events: bool) -> Self {
        self.report_events = report_events;
        self
    }

    /// the collider's shape
    #[must_use]
    pub const fn shape(&self) -> ColliderShape {
        self.shape
    }

    /// mass per cubic meter, which gives the body its mass
    #[must_use]
    pub const fn density(&self) -> f32 {
        self.density
    }

    /// how much the collider resists sliding
    #[must_use]
    pub const fn friction(&self) -> f32 {
        self.friction
    }

    /// how much the collider bounces
    #[must_use]
    pub const fn restitution(&self) -> f32 {
        self.restitution
    }

    /// whether it only detects overlaps, without pushing anything
    #[must_use]
    pub const fn sensor(&self) -> bool {
        self.sensor
    }

    /// which colliders this one interacts with
    #[must_use]
    pub const fn groups(&self) -> CollisionGroups {
        self.groups
    }

    /// whether contacts with this collider are reported as events
    #[must_use]
    pub const fn report_events(&self) -> bool {
        self.report_events
    }
}

/// a body's velocity: linear in m/s and angular in rad/s around each world
/// axis.
///
/// physics writes it after every tick on a body that has it; a value written by
/// anything else is the body's new velocity on the next tick. only dynamic and
/// velocity-kinematic bodies take a new one, the others only report theirs.
/// each part is finite and at most `MAX_LINEAR_SPEED` or `MAX_ANGULAR_SPEED`
/// long
#[derive(Component, Debug, Clone, Copy, PartialEq, Default)]
pub struct PhysicsVelocity {
    linear: [f32; 3],
    angular: [f32; 3],
}

impl PhysicsVelocity {
    /// not moving or turning
    pub const ZERO: Self = Self {
        linear: [0.0; 3],
        angular: [0.0; 3],
    };

    /// a velocity in m/s and rad/s
    ///
    /// # Errors
    ///
    /// Returns a [`PhysicsValueError`] if a part isn't finite or is too fast.
    pub fn new(linear: [f32; 3], angular: [f32; 3]) -> Result<Self, PhysicsValueError> {
        Ok(Self {
            linear: check_vector("linear velocity", linear, MAX_LINEAR_SPEED)?,
            angular: check_vector("angular velocity", angular, MAX_ANGULAR_SPEED)?,
        })
    }

    /// physics' own write. the sync has already clamped it into range
    pub(crate) const fn from_sync(linear: [f32; 3], angular: [f32; 3]) -> Self {
        Self { linear, angular }
    }

    /// movement in m/s
    #[must_use]
    pub const fn linear(&self) -> [f32; 3] {
        self.linear
    }

    /// turning in rad/s about each axis
    #[must_use]
    pub const fn angular(&self) -> [f32; 3] {
        self.angular
    }
}

/// a force (N) and torque (N·m) through the body's center of mass, applied
/// every tick until it is changed or removed. only dynamic bodies feel it.
/// each part is finite and at most `MAX_FORCE` long
#[derive(Component, Debug, Clone, Copy, PartialEq, Default)]
pub struct PhysicsExternalForce {
    force: [f32; 3],
    torque: [f32; 3],
}

impl PhysicsExternalForce {
    /// a force in N and a torque in N·m
    ///
    /// # Errors
    ///
    /// Returns a [`PhysicsValueError`] if a part isn't finite or is longer than
    /// `MAX_FORCE`.
    pub fn new(force: [f32; 3], torque: [f32; 3]) -> Result<Self, PhysicsValueError> {
        Ok(Self {
            force: check_vector("force", force, MAX_FORCE)?,
            torque: check_vector("torque", torque, MAX_FORCE)?,
        })
    }

    /// the force, in N
    #[must_use]
    pub const fn force(&self) -> [f32; 3] {
        self.force
    }

    /// the torque, in N·m
    #[must_use]
    pub const fn torque(&self) -> [f32; 3] {
        self.torque
    }
}

/// a one-off push: a linear impulse (N·s) and angular impulse (N·m·s) through
/// the center of mass, applied on the next tick and then reset to zero by
/// physics.
///
/// only dynamic bodies feel it. writing the same value again pushes again. each
/// part is finite and at most `MAX_IMPULSE` long
#[derive(Component, Debug, Clone, Copy, PartialEq, Default)]
pub struct PhysicsExternalImpulse {
    linear: [f32; 3],
    angular: [f32; 3],
}

impl PhysicsExternalImpulse {
    /// no push
    pub const ZERO: Self = Self {
        linear: [0.0; 3],
        angular: [0.0; 3],
    };

    /// an impulse in N·s and an angular impulse in N·m·s
    ///
    /// # Errors
    ///
    /// Returns a [`PhysicsValueError`] if a part isn't finite or is longer than
    /// `MAX_IMPULSE`.
    pub fn new(linear: [f32; 3], angular: [f32; 3]) -> Result<Self, PhysicsValueError> {
        Ok(Self {
            linear: check_vector("linear impulse", linear, MAX_IMPULSE)?,
            angular: check_vector("angular impulse", angular, MAX_IMPULSE)?,
        })
    }

    /// the impulse, in N·s
    #[must_use]
    pub const fn linear(&self) -> [f32; 3] {
        self.linear
    }

    /// the angular impulse, in N·m·s
    #[must_use]
    pub const fn angular(&self) -> [f32; 3] {
        self.angular
    }

    /// whether there is nothing to apply
    #[must_use]
    pub fn is_zero(&self) -> bool {
        *self == Self::ZERO
    }
}
