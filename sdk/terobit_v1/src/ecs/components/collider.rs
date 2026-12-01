use terobit_v1_abi::ecs::components::collider::{
    COLLIDER_COMPONENT_ID, COLLIDER_SHAPE_CAPSULE, COLLIDER_SHAPE_CUBOID, COLLIDER_SHAPE_CYLINDER,
    COLLIDER_SHAPE_SPHERE, DEFAULT_DENSITY, DEFAULT_FRICTION, MAX_DENSITY, MAX_FRICTION,
    MAX_RESTITUTION, MAX_SHAPE_SIZE, MIN_DENSITY, MIN_SHAPE_SIZE,
};

use crate::ecs::components::{Component, ComponentId, physics_math::clamp};

/// A collision shape centered on the entity.
///
/// With a [`RigidBody`](super::RigidBody) it is part of that body and gives it
/// mass; without one it is a fixed collider at the entity's
/// [`Transform`](super::Transform), like a floor. The `Transform`'s scale is
/// ignored: the shape's sizes are its size.
///
/// Build one with [`cuboid`](Self::cuboid), [`cube`](Self::cube),
/// [`sphere`](Self::sphere), [`capsule`](Self::capsule) or
/// [`cylinder`](Self::cylinder). Every size is clamped to 0.01 to 1,000 m and
/// every setter clamps too, so a built collider is never rejected.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Collider {
    shape: u32,
    size: [f32; 3],
    density: f32,
    friction: f32,
    restitution: f32,
    sensor: u32,
    memberships: u32,
    filter: u32,
    report_events: u32,
}

impl Component for Collider {
    const ID: ComponentId = COLLIDER_COMPONENT_ID;
}

/// A size clamped into range. NaN is the smallest size.
const fn size(value: f32) -> f32 {
    clamp(value, MIN_SHAPE_SIZE, MAX_SHAPE_SIZE, MIN_SHAPE_SIZE)
}

impl Collider {
    const fn new(shape: u32, size: [f32; 3]) -> Self {
        Self {
            shape,
            size,
            density: DEFAULT_DENSITY,
            friction: DEFAULT_FRICTION,
            restitution: 0.0,
            sensor: 0,
            memberships: u32::MAX,
            filter: u32::MAX,
            report_events: 0,
        }
    }

    /// A box with these half extents: it reaches `hx` either side of the
    /// entity along X, and so on.
    #[must_use]
    pub const fn cuboid(hx: f32, hy: f32, hz: f32) -> Self {
        Self::new(COLLIDER_SHAPE_CUBOID, [size(hx), size(hy), size(hz)])
    }

    /// A cube with sides `side` long, matching `Mesh::cube(side)`.
    #[must_use]
    pub fn cube(side: f32) -> Self {
        let half = side / 2.0;
        Self::cuboid(half, half, half)
    }

    /// a ball with this radius
    #[must_use]
    pub const fn sphere(radius: f32) -> Self {
        Self::new(COLLIDER_SHAPE_SPHERE, [size(radius), 0.0, 0.0])
    }

    /// A capsule along Y: a cylinder `2 * half_height` tall with half
    /// spheres of `radius` on each end.
    #[must_use]
    pub const fn capsule(half_height: f32, radius: f32) -> Self {
        Self::new(
            COLLIDER_SHAPE_CAPSULE,
            [size(half_height), size(radius), 0.0],
        )
    }

    /// A cylinder along Y, `2 * half_height` tall.
    #[must_use]
    pub const fn cylinder(half_height: f32, radius: f32) -> Self {
        Self::new(
            COLLIDER_SHAPE_CYLINDER,
            [size(half_height), size(radius), 0.0],
        )
    }

    /// kg/m³, clamped to 0.001 to 100,000; NaN is the default, 1. Sets the
    /// body's mass.
    #[must_use]
    pub const fn density(mut self, density: f32) -> Self {
        self.density = clamp(density, MIN_DENSITY, MAX_DENSITY, DEFAULT_DENSITY);
        self
    }

    /// From 0 (ice) to 10, clamped; NaN is the default, 0.5.
    #[must_use]
    pub const fn friction(mut self, friction: f32) -> Self {
        self.friction = clamp(friction, 0.0, MAX_FRICTION, DEFAULT_FRICTION);
        self
    }

    /// Bounciness from 0 (none) to 1 (keeps all its energy), clamped; NaN is
    /// 0.
    #[must_use]
    pub const fn restitution(mut self, restitution: f32) -> Self {
        self.restitution = clamp(restitution, 0.0, MAX_RESTITUTION, 0.0);
        self
    }

    /// A sensor detects overlaps but never pushes anything.
    #[must_use]
    pub fn sensor(mut self, on: bool) -> Self {
        self.sensor = u32::from(on);
        self
    }

    /// Which collision groups this collider is in, and which it touches. Two
    /// colliders touch when each one's `memberships` shares a bit with the
    /// other's `filter`. Every collider starts in all groups, touching all.
    #[must_use]
    pub const fn groups(mut self, memberships: u32, filter: u32) -> Self {
        self.memberships = memberships;
        self.filter = filter;
        self
    }

    /// Sends this module a contact notice whenever this collider starts or
    /// stops touching another one, sensors included, read with
    /// [`physics::contacts`](crate::physics::contacts) in the post-physics
    /// stage. Off by default. Changing it on an existing collider takes
    /// effect at the next physics tick.
    #[must_use]
    pub const fn report_events(mut self) -> Self {
        self.report_events = 1;
        self
    }

    /// The shape tag and sizes, for physics queries.
    pub(crate) const fn shape_parts(&self) -> (u32, [f32; 3]) {
        (self.shape, self.size)
    }
}
