//! physics spike: 1,000 dynamic bodies (boxes and spheres) dropped onto a
//! fixed ground, stepped 10,000 times at 1/60 s with rapier directly. prints
//! the time per step and a hash of every body's position, rotation and
//! velocities at the end, so two runs can be compared. numbers are in
//! docs/PHYSICS.md; `spike_sync` runs the same scene through
//! `PhysicsPlugin`. the second command builds rapier in its cross-platform
//! determinism mode, which gives a different hash than the first.
//!
//! ```text
//! cargo run --profile release-dev -p runtime_physics --example spike
//! cargo run --profile release-dev -p runtime_physics --example spike --features rapier3d/enhanced-determinism
//! ```

#![allow(
    clippy::print_stdout,
    reason = "an example reports its results on stdout"
)]

mod common;

use std::time::Instant;

use rapier3d::prelude::*;

use common::{BODIES, GROUND_HALF_EXTENTS, GROUND_Y, STEPS, Shape};

fn build_world() -> PhysicsWorld {
    let mut world = PhysicsWorld::default();
    world.integration_parameters.dt = 1.0 / 60.0;
    let [hx, hy, hz] = GROUND_HALF_EXTENTS;
    world.insert(
        RigidBodyBuilder::fixed().translation(Vector::new(0.0, GROUND_Y, 0.0)),
        ColliderBuilder::cuboid(hx, hy, hz),
    );
    for body in common::bodies(BODIES) {
        let collider = match body.shape {
            Shape::Cuboid([x, y, z]) => ColliderBuilder::cuboid(x, y, z),
            Shape::Ball(radius) => ColliderBuilder::ball(radius),
        };
        world.insert(
            RigidBodyBuilder::dynamic().translation(Vector::from_array(body.position)),
            collider,
        );
    }
    world
}

fn main() {
    let mut world = build_world();
    let mut steps = Vec::with_capacity(STEPS as usize);
    let started = Instant::now();
    for _ in 0..STEPS {
        let step = Instant::now();
        world.step();
        steps.push(step.elapsed());
    }
    let total = started.elapsed();
    let sleeping = world.bodies.iter().filter(|(_, b)| b.is_sleeping()).count();
    common::report(
        "rapier directly",
        &steps,
        total,
        sleeping,
        &common::hash(&world.bodies),
    );
}
