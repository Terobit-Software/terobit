//! Spawns a camera, a light, a floor and a grid of colored cubes, then every
//! frame spins and bobs the cubes in place through a MIRROR query: the host
//! copies the rows into this module's memory before the stage, the module
//! edits them there, and the host writes the edited rows back after it.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]

use std::cell::Cell;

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
/// Side length of each cube; the floor is the only other mesh.
const CUBE_SIZE: f32 = 1.0;
/// How far each cube bobs up and down.
const BOB_HEIGHT: f32 = 0.25;

thread_local! {
    /// Set once a query error is logged, so it isn't logged every frame.
    static LOGGED: Cell<bool> = const { Cell::new(false) };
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
                (GRID as f32).mul_add(SPACING, 4.0),
                (GRID as f32).mul_add(SPACING, 4.0),
            ))
            .with(Color::rgb(0.25, 0.25, 0.3)),
        "floor",
    );

    let offset = (GRID - 1) as f32 * SPACING / 2.0;
    let mut cubes = 0;
    for row in 0..GRID {
        for column in 0..GRID {
            let position = [
                (column as f32).mul_add(SPACING, -offset),
                0.5,
                (row as f32).mul_add(SPACING, -offset),
            ];
            // red along X, blue along Z
            let color = Color::rgb(
                column as f32 / (GRID - 1) as f32,
                0.4,
                row as f32 / (GRID - 1) as f32,
            );
            let cube = EntityBuilder::new()
                .with(Transform::IDENTITY.translation(position))
                .with(Mesh::cube(CUBE_SIZE))
                .with(color);
            if spawn(cube, "cube").is_some() {
                cubes += 1;
            }
        }
    }

    log(&format!("spawned {cubes} cubes"));
}

#[update::pre_render]
fn spin() {
    if let Err(e) = move_cubes()
        && !LOGGED.replace(true)
    {
        log(&format!("failed to move the cubes: {e}"));
    }
    log(&(1.0 / FrameInfo::get().delta_secs()).to_string());
}

/// Every entity of this module with a mesh and a transform: the cubes and the
/// floor. Mirrored on first use; after that the host keeps the copy current.
type Meshes = Mirror<(Read<Mesh>, Write<Transform>)>;

fn move_cubes() -> Result<(), QueryError> {
    let elapsed = FrameInfo::get().elapsed_secs() as f32;
    let cube = Mesh::cube(CUBE_SIZE);
    let mut meshes = Meshes::open()?;
    for row in 0..meshes.len() {
        if *meshes.get::<Mesh>(row)? != cube {
            continue;
        }
        // handing the row out mutably marks it for writeback
        let transform = meshes.get_mut::<Transform>(row)?;
        let [x, _, z] = transform.translation;
        // cubes further along X and Z run a little ahead, so the grid ripples
        let phase = (x + z) * 0.2;
        transform.translation[1] = BOB_HEIGHT.mul_add(elapsed.mul_add(2.0, phase).sin(), 0.5);
        transform.rotation = axis_angle([0.0, 1.0, 0.0], elapsed.mul_add(SPIN_SPEED, phase));
    }
    Ok(())
}
