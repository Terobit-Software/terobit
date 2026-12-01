//! the spike scene through `PhysicsPlugin`: the same 1,000 bodies spawned as
//! `PhysicsBody` and `PhysicsCollider` entities, and each step one run of
//! `FixedUpdate` (`SyncIn`, the rapier step, `SyncOut`). the difference from
//! `spike` is the cost of the sync. numbers are in docs/PHYSICS.md.
//!
//! the hash differs from `spike`'s only because the step is `Time<Fixed>`'s
//! 16,666,666 ns rather than `1.0 / 60.0`: rapier stepped directly with that
//! length gives the same hash, so the sync hands rapier exactly the scene.
//! it must be the same on every run.
//!
//! ```text
//! cargo run --profile release-dev -p runtime_physics --example spike_sync
//! ```

#![allow(
    clippy::print_stdout,
    reason = "an example reports its results on stdout"
)]

mod common;

use std::time::Instant;

use bevy_app::{App, FixedUpdate};
use bevy_time::TimePlugin;
use bevy_transform::components::Transform;
use runtime_physics::{
    PhysicsBody, PhysicsCollider, PhysicsPlugin, PhysicsValueError, PhysicsWorld,
};

use common::{BODIES, GROUND_HALF_EXTENTS, GROUND_Y, STEPS, Shape};

fn main() -> Result<(), PhysicsValueError> {
    let mut app = App::new();
    app.add_plugins((TimePlugin, PhysicsPlugin::default()));
    let [hx, hy, hz] = GROUND_HALF_EXTENTS;
    app.world_mut().spawn((
        PhysicsBody::fixed(),
        PhysicsCollider::cuboid(hx, hy, hz)?,
        Transform::from_xyz(0.0, GROUND_Y, 0.0),
    ));
    for body in common::bodies(BODIES) {
        let collider = match body.shape {
            Shape::Cuboid([x, y, z]) => PhysicsCollider::cuboid(x, y, z)?,
            Shape::Ball(radius) => PhysicsCollider::sphere(radius)?,
        };
        let [x, y, z] = body.position;
        app.world_mut().spawn((
            PhysicsBody::dynamic(),
            collider,
            Transform::from_xyz(x, y, z),
        ));
    }

    let mut steps = Vec::with_capacity(STEPS as usize);
    let started = Instant::now();
    for _ in 0..STEPS {
        let step = Instant::now();
        app.world_mut().run_schedule(FixedUpdate);
        steps.push(step.elapsed());
    }
    let total = started.elapsed();

    let world = app.world().resource::<PhysicsWorld>().rapier();
    let sleeping = world.bodies.iter().filter(|(_, b)| b.is_sleeping()).count();
    common::report(
        "through PhysicsPlugin (SyncIn, step, SyncOut)",
        &steps,
        total,
        sleeping,
        &common::hash(&world.bodies),
    );
    Ok(())
}
