//! Physics from a module: a fixed ground, a stack of dynamic cubes, one cube
//! that hops at the stack every couple of seconds from an `ExternalImpulse`,
//! and a kinematic platform swinging back and forth with a cube riding it.
//!
//! Everything that moves is driven in the pre-physics stage, which runs once
//! per physics tick, so it advances by the tick's length, never the frame's.
//!
//! Once a second it also raycasts down onto the stack, and onto a row of
//! cubes the realm's second module (`neighbor`) owns, and logs what it hit:
//! its own cubes by handle, the neighbor's through a read-only handle.

use std::cell::Cell;

use terobit_v1::{
    ecs::{Entity, EntityBuilder},
    physics::{self, Target},
    prelude::*,
};

/// Cubes per side of the stack's footprint.
const STACK_SIDE: usize = 3;
/// Layers in the stack.
const STACK_LAYERS: usize = 4;
/// Side length of every cube.
const CUBE_SIZE: f32 = 1.0;
/// Half the ground's width and depth.
const GROUND_HALF: f32 = 15.0;
/// Where the hopping cube starts.
const HOPPER_START: [f32; 3] = [-6.0, 0.5, 0.0];
/// Seconds between hops.
const HOP_PERIOD_SECS: f64 = 2.0;
/// Push towards the stack, and up, in N·s. The cube is 1 kg (1 m³ at the
/// default density), so this is also the speed it leaves at.
const HOP_TOWARD: f32 = 4.0;
const HOP_UP: f32 = 5.0;
/// The platform swings along X around this point.
const PLATFORM_CENTER: [f32; 3] = [7.0, 1.0, 0.0];
/// How far either way it swings.
const PLATFORM_SWING: f32 = 3.0;
/// Radians per second of its swing.
const PLATFORM_SPEED: f64 = 0.8;

/// Seconds between looks down.
const LOOK_PERIOD_SECS: f64 = 1.0;
/// Where the looks start: above the stack, and above the neighbor's row.
const LOOKS: [(&str, [f32; 3]); 2] = [("stack", [0.0, 20.0, 0.0]), ("row", [0.0, 20.0, -4.0])];

thread_local! {
    static PLATFORM: Cell<Option<Entity>> = const { Cell::new(None) };
    /// Set once a hop fails, so it isn't logged every time.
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

/// A dynamic cube with a mesh at `at`. It carries a `Velocity`, so physics
/// reports where it's heading.
fn cube(at: [f32; 3], color: Color) -> EntityBuilder {
    EntityBuilder::new()
        .with(Transform::IDENTITY.translation(at))
        .with(Mesh::cube(CUBE_SIZE))
        .with(color)
        .with(RigidBody::dynamic())
        .with(Collider::cube(CUBE_SIZE))
        .with(Velocity::ZERO)
}

#[main]
fn main() {
    set_title("physics_cubes1");

    spawn(
        EntityBuilder::new()
            .with(
                Transform::IDENTITY
                    .translation([0.0, 8.0, 18.0])
                    .rotation(axis_angle([1.0, 0.0, 0.0], -0.4)),
            )
            .with(Camera::DEFAULT),
        "camera",
    );
    spawn(
        EntityBuilder::new()
            .with(Transform::IDENTITY.rotation(axis_angle([1.0, 0.0, 0.0], -1.0)))
            .with(DirectionalLight::new(8_000.0).shadows(true)),
        "light",
    );

    // a fixed slab whose top is at y = 0. No RigidBody: a collider alone is
    // fixed where its Transform is
    spawn(
        EntityBuilder::new()
            .with(Transform::IDENTITY.translation([0.0, -0.5, 0.0]))
            .with(Mesh::cuboid([GROUND_HALF * 2.0, 1.0, GROUND_HALF * 2.0]))
            .with(Color::rgb(0.25, 0.25, 0.3))
            .with(Collider::cuboid(GROUND_HALF, 0.5, GROUND_HALF)),
        "ground",
    );

    // the stack, each layer a little above where it rests so it settles
    let offset = (STACK_SIDE - 1) as f32 * CUBE_SIZE / 2.0;
    let mut cubes = 0;
    for layer in 0..STACK_LAYERS {
        for row in 0..STACK_SIDE {
            for column in 0..STACK_SIDE {
                let at = [
                    column as f32 * CUBE_SIZE - offset,
                    0.5 + layer as f32 * (CUBE_SIZE + 0.01),
                    row as f32 * CUBE_SIZE - offset,
                ];
                let shade = layer as f32 / STACK_LAYERS as f32;
                let color = Color::rgb(0.9, 0.5 + 0.4 * shade, 0.2);
                if spawn(cube(at, color), "stack cube").is_some() {
                    cubes += 1;
                }
            }
        }
    }

    // the hopper is the only entity with an ExternalImpulse, so a query on
    // it finds just this cube
    spawn(
        cube(HOPPER_START, Color::rgb(0.2, 0.4, 0.95)).with(ExternalImpulse::ZERO),
        "hopper",
    );

    // a kinematic platform follows its Transform, carrying what's on it
    let platform = spawn(
        EntityBuilder::new()
            .with(Transform::IDENTITY.translation(PLATFORM_CENTER))
            .with(Mesh::cuboid([3.0, 0.4, 3.0]))
            .with(Color::rgb(0.3, 0.8, 0.4))
            .with(RigidBody::kinematic_position())
            .with(Collider::cuboid(1.5, 0.2, 1.5)),
        "platform",
    );
    PLATFORM.set(platform);
    let [x, y, z] = PLATFORM_CENTER;
    spawn(cube([x, y + 0.75, z], Color::rgb(0.9, 0.9, 0.9)), "rider");

    log(&format!(
        "spawned a stack of {cubes} cubes, a hopper and a platform"
    ));
}

#[update::pre_physics]
fn drive() {
    let info = FrameInfo::get();
    let seconds = info.tick() as f64 * info.fixed_delta_secs();

    if let Some(platform) = PLATFORM.get() {
        let swing = PLATFORM_SWING * (seconds * PLATFORM_SPEED).sin() as f32;
        let [x, y, z] = PLATFORM_CENTER;
        platform.insert(Transform::IDENTITY.translation([x + swing, y, z]));
    }

    let ticks_per_look = (LOOK_PERIOD_SECS / info.fixed_delta_secs()).round() as u64;
    if ticks_per_look > 0 && info.tick().is_multiple_of(ticks_per_look) {
        for (what, from) in LOOKS {
            look_down(what, from);
        }
    }

    let ticks_per_hop = (HOP_PERIOD_SECS / info.fixed_delta_secs()).round() as u64;
    if ticks_per_hop > 0
        && info.tick().is_multiple_of(ticks_per_hop)
        && let Err(e) = hop()
        && !LOGGED.replace(true)
    {
        log(&format!("failed to make the hopper hop: {e}"));
    }
}

/// Pushes the hopper up and towards the middle of the stack, wherever it is.
/// Applied on this tick's step, then physics sets it back to zero.
fn hop() -> Result<(), QueryError> {
    let hoppers = Query::<(Read<Transform>, With<ExternalImpulse>)>::query()?;
    for row in 0..hoppers.len() {
        let [x, _, z] = hoppers.get::<Transform>(row)?.translation;
        let distance = (x * x + z * z).sqrt().max(0.1);
        let push = [
            -x / distance * HOP_TOWARD,
            HOP_UP,
            -z / distance * HOP_TOWARD,
        ];
        hoppers.entity(row)?.insert(ExternalImpulse::linear(push));
    }
    Ok(())
}

/// Raycasts straight down from `from` and logs what it hit.
fn look_down(what: &str, from: [f32; 3]) {
    let Some(hit) = physics::raycast(from, [0.0, -1.0, 0.0], 50.0) else {
        log(&format!("looking down at the {what}: nothing"));
        return;
    };
    let [x, y, z] = hit.point;
    let at = format!("({x:.2}, {y:.2}, {z:.2}), {:.2} m down", hit.distance);
    match hit.target {
        Some(Target::Own(entity)) => log(&format!(
            "looking down at the {what}: our cube in slot {} at {at}",
            entity.slot()
        )),
        Some(Target::Foreign(entity)) => {
            // read-only: we can read where it is, never move it
            let center = match entity.get::<Transform>() {
                Ok(Some(t)) => format!("{:.2?}", t.translation),
                Ok(None) => "somewhere".to_string(),
                Err(e) => format!("unknown ({e})"),
            };
            log(&format!(
                "looking down at the {what}: another module's cube centered at {center}, hit at {at}"
            ));
        }
        None => log(&format!(
            "looking down at the {what}: something we have no handle for, at {at}"
        )),
    }
}
