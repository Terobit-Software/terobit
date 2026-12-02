//! A second module in the `physics_cubes1` realm. It owns a short row of
//! purple cubes behind the stack, so the main module's raycasts hit
//! entities it doesn't own and get read-only handles to them.

#![allow(
    clippy::cast_precision_loss,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]

use terobit_v1::{ecs::EntityBuilder, prelude::*};

/// Where the row starts, and how far apart its cubes are along X.
const ROW_START: [f32; 3] = [-2.0, 0.5, -4.0];
const ROW_SPACING: f32 = 2.0;
const ROW_LEN: usize = 3;

#[main]
fn main() {
    let mut cubes = 0;
    for i in 0..ROW_LEN {
        let [x, y, z] = ROW_START;
        let cube = EntityBuilder::new()
            .with(Transform::IDENTITY.translation([(i as f32).mul_add(ROW_SPACING, x), y, z]))
            .with(Mesh::cube(1.0))
            .with(Color::rgb(0.6, 0.2, 0.8))
            .with(RigidBody::dynamic())
            .with(Collider::cube(1.0));
        match cube.spawn() {
            Ok(_) => cubes += 1,
            Err(e) => log(&format!("failed to spawn a neighbor cube: {e}")),
        }
    }
    log(&format!("neighbor spawned {cubes} cubes"));
}
