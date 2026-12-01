//! physics spike: 1,000 dynamic bodies (boxes and spheres) dropped onto a
//! fixed ground, stepped 10,000 times at 1/60 s. prints the time per step and
//! a hash of every body's position, rotation and velocities at the end, so two
//! runs can be compared. numbers are in docs/PHYSICS.md. the second command
//! builds rapier in its cross-platform determinism mode, which gives a
//! different hash than the first.
//!
//! ```text
//! cargo run --profile release-dev -p runtime_physics --example spike
//! cargo run --profile release-dev -p runtime_physics --example spike --features rapier3d/enhanced-determinism
//! ```

use std::time::{Duration, Instant};

use rapier3d::prelude::*;

const BODIES: u32 = 1_000;
const STEPS: u32 = 10_000;
const DT: f32 = 1.0 / 60.0;

/// a fixed pseudo random sequence, so every run builds the same scene
struct Lcg(u64);

impl Lcg {
    /// a value in `[0, 1)`
    fn next(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
}

fn build_world() -> PhysicsWorld {
    let mut world = PhysicsWorld::default();
    world.integration_parameters.dt = DT;

    // a 200 m square ground slab whose top face is at y = 0
    world.insert(
        RigidBodyBuilder::fixed().translation(Vector::new(0.0, -0.5, 0.0)),
        ColliderBuilder::cuboid(100.0, 0.5, 100.0),
    );

    // 10 x 10 columns, 10 layers, 1.5 m apart, each nudged a little so the
    // stacks topple instead of settling straight down
    let mut rng = Lcg(0x7e70_b17);
    for i in 0..BODIES {
        let (x, z, layer) = (i % 10, (i / 10) % 10, i / 100);
        let position = Vector::new(
            x as f32 * 1.5 - 7.0 + rng.next() * 0.2,
            2.0 + layer as f32 * 1.5,
            z as f32 * 1.5 - 7.0 + rng.next() * 0.2,
        );
        let collider = if i % 2 == 0 {
            ColliderBuilder::cuboid(
                0.3 + rng.next() * 0.2,
                0.3 + rng.next() * 0.2,
                0.3 + rng.next() * 0.2,
            )
        } else {
            ColliderBuilder::ball(0.3 + rng.next() * 0.2)
        };
        world.insert(RigidBodyBuilder::dynamic().translation(position), collider);
    }
    world
}

/// blake3 of every body's translation, rotation, linear and angular velocity
/// bits, in handle order
fn hash(world: &PhysicsWorld) -> String {
    let mut hasher = blake3::Hasher::new();
    let mut bodies: Vec<_> = world.bodies.iter().collect();
    bodies.sort_by_key(|(handle, _)| handle.into_raw_parts());
    for (_, body) in bodies {
        let rotation = body.rotation();
        for value in body
            .translation()
            .to_array()
            .into_iter()
            .chain([rotation.x, rotation.y, rotation.z, rotation.w])
            .chain(body.linvel().to_array())
            .chain(body.angvel().to_array())
        {
            hasher.update(&value.to_bits().to_le_bytes());
        }
    }
    hasher.finalize().to_hex().to_string()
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

    let ms = |d: Duration| d.as_secs_f64() * 1_000.0;
    let first: Duration = steps[..600].iter().sum();
    let mut sorted = steps.clone();
    sorted.sort();
    let sleeping = world.bodies.iter().filter(|(_, b)| b.is_sleeping()).count();

    println!("bodies: {BODIES} dynamic + 1 fixed, steps: {STEPS} at {DT} s");
    println!("total: {:.0} ms", ms(total));
    println!("mean per step: {:.3} ms", ms(total) / f64::from(STEPS));
    println!(
        "mean of the first 600 steps (10 s, bodies falling): {:.3} ms",
        ms(first) / 600.0
    );
    println!(
        "median: {:.3} ms, p99: {:.3} ms, max: {:.3} ms",
        ms(sorted[sorted.len() / 2]),
        ms(sorted[sorted.len() * 99 / 100]),
        ms(sorted[sorted.len() - 1])
    );
    println!("sleeping at the end: {sleeping}");
    println!("state hash: {}", hash(&world));
}
