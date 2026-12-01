//! the spike scene and its state hash, shared by both spike examples and the
//! determinism tests (`src/tests/sim.rs` includes this file)

#![allow(
    clippy::print_stdout,
    reason = "an example reports its results on stdout"
)]
#![allow(
    clippy::cast_precision_loss,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]
// each includer uses a different part
#![allow(dead_code)]

use rapier3d::prelude::RigidBodySet;

/// bodies in the full scene
pub const BODIES: u32 = 1_000;
/// steps the examples run
pub const STEPS: u32 = 10_000;

/// the ground: a 200 m square slab, half extents, whose top face is at y = 0
pub const GROUND_HALF_EXTENTS: [f32; 3] = [100.0, 0.5, 100.0];
pub const GROUND_Y: f32 = -0.5;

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

pub enum Shape {
    /// half extents
    Cuboid([f32; 3]),
    /// radius
    Ball(f32),
}

pub struct SceneBody {
    pub position: [f32; 3],
    pub shape: Shape,
}

/// the first `count` bodies: 10 x 10 columns, 10 layers, 1.5 m apart, each
/// nudged a little so the stacks topple instead of settling straight down.
/// half boxes, half spheres, of random size
pub fn bodies(count: u32) -> Vec<SceneBody> {
    let mut rng = Lcg(0x07e7_0b17);
    (0..count)
        .map(|i| {
            let (x, z, layer) = (i % 10, (i / 10) % 10, i / 100);
            let position = [
                rng.next().mul_add(0.2, (x as f32).mul_add(1.5, -7.0)),
                (layer as f32).mul_add(1.5, 2.0),
                rng.next().mul_add(0.2, (z as f32).mul_add(1.5, -7.0)),
            ];
            let shape = if i % 2 == 0 {
                Shape::Cuboid([
                    rng.next().mul_add(0.2, 0.3),
                    rng.next().mul_add(0.2, 0.3),
                    rng.next().mul_add(0.2, 0.3),
                ])
            } else {
                Shape::Ball(rng.next().mul_add(0.2, 0.3))
            };
            SceneBody { position, shape }
        })
        .collect()
}

/// blake3 of every body's translation, rotation, linear and angular velocity
/// bits, in handle order
pub fn hash(bodies: &RigidBodySet) -> String {
    let mut hasher = blake3::Hasher::new();
    let mut sorted: Vec<_> = bodies.iter().collect();
    sorted.sort_by_key(|(handle, _)| handle.into_raw_parts());
    for (_, body) in sorted {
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

/// prints the time per step and the end state, the same for both examples
pub fn report(
    title: &str,
    steps: &[std::time::Duration],
    total: std::time::Duration,
    sleeping: usize,
    hash: &str,
) {
    use std::time::Duration;
    let ms = |d: Duration| d.as_secs_f64() * 1_000.0;
    let first: Duration = steps.iter().take(600).sum();
    let mut sorted = steps.to_vec();
    sorted.sort();
    let at = |q: usize| sorted.get(q).copied().unwrap_or_default();
    let count = steps.len().max(1);
    println!("{title}");
    println!(
        "bodies: {BODIES} dynamic + 1 fixed, steps: {} at 1/60 s",
        steps.len()
    );
    println!("total: {:.0} ms", ms(total));
    println!("mean per step: {:.3} ms", ms(total) / count as f64);
    println!(
        "mean of the first 600 steps (10 s, bodies falling): {:.3} ms",
        ms(first) / 600.0
    );
    println!(
        "median: {:.3} ms, p99: {:.3} ms, max: {:.3} ms",
        ms(at(count / 2)),
        ms(at(count * 99 / 100)),
        ms(at(count - 1))
    );
    println!("sleeping at the end: {sleeping}");
    println!("state hash: {hash}");
}
