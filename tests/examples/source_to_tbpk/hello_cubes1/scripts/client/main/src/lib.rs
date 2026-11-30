//! Spawns a camera, a light, a floor and a grid of colored cubes, then spins
//! the cubes every frame by inserting a new `Transform`.

use std::cell::RefCell;

use terobit_v1::{
    ecs::{Entity, EntityBuilder},
    prelude::*,
};

/// Cubes per side of the grid.
const GRID: usize = 5;
/// Distance between cube centers.
const SPACING: f32 = 2.0;
/// Radians per second each cube spins.
const SPIN_SPEED: f32 = 1.0;

thread_local! {
    /// Each cube and where it sits.
    static CUBES: RefCell<Vec<(Entity, [f32; 3])>> = const { RefCell::new(Vec::new()) };
}

/// A rotation of `angle` radians around the unit `axis`, as `[x, y, z, w]`.
fn axis_angle(axis: [f32; 3], angle: f32) -> [f32; 4] {
    let (sin, cos) = (angle * 0.5).sin_cos();
    [axis[0] * sin, axis[1] * sin, axis[2] * sin, cos]
}

fn spawn(builder: EntityBuilder, what: &str) -> Option<Entity> {
    match builder.spawn() {
        Ok(entity) => Some(entity),
        Err(e) => {
            log(&format!("failed to spawn the {what}: {e}"));
            None
        }
    }
}

#[main]
fn main() {
    set_title("hello_cubes1");

    // above and behind the grid, tilted down at it
    spawn(
        EntityBuilder::new()
            .with(
                Transform::IDENTITY
                    .translation([0.0, 7.0, 14.0])
                    .rotation(axis_angle([1.0, 0.0, 0.0], -0.45)),
            )
            .with(Camera::DEFAULT),
        "camera",
    );

    // shining down and forward
    spawn(
        EntityBuilder::new()
            .with(Transform::IDENTITY.rotation(axis_angle([1.0, 0.0, 0.0], -1.0)))
            .with(DirectionalLight::new(8_000.0).shadows(true)),
        "light",
    );

    spawn(
        EntityBuilder::new()
            .with(Transform::IDENTITY.translation([0.0, -0.5, 0.0]))
            .with(Mesh::plane(
                GRID as f32 * SPACING + 4.0,
                GRID as f32 * SPACING + 4.0,
            ))
            .with(Color::rgb(0.25, 0.25, 0.3)),
        "floor",
    );

    let offset = (GRID - 1) as f32 * SPACING / 2.0;
    for row in 0..GRID {
        for column in 0..GRID {
            let position = [
                column as f32 * SPACING - offset,
                0.5,
                row as f32 * SPACING - offset,
            ];
            // red along X, blue along Z
            let color = Color::rgb(
                column as f32 / (GRID - 1) as f32,
                0.4,
                row as f32 / (GRID - 1) as f32,
            );
            let cube = EntityBuilder::new()
                .with(Transform::IDENTITY.translation(position))
                .with(Mesh::cube(1.0))
                .with(color);
            if let Some(entity) = spawn(cube, "cube") {
                CUBES.with_borrow_mut(|cubes| cubes.push((entity, position)));
            }
        }
    }

    CUBES.with_borrow(|cubes| log(&format!("spawned {} cubes", cubes.len())));
}

#[update::pre_render]
fn spin() {
    let elapsed = FrameInfo::get().elapsed_secs() as f32;
    CUBES.with_borrow(|cubes| {
        for (i, (cube, position)) in cubes.iter().enumerate() {
            // each cube a little ahead of the last, so the grid ripples
            let angle = elapsed * SPIN_SPEED + i as f32 * 0.2;
            cube.insert(
                Transform::IDENTITY
                    .translation(*position)
                    .rotation(axis_angle([0.0, 1.0, 0.0], angle)),
            );
        }
    });
}
