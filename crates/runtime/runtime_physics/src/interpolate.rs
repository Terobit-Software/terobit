//! client only: drawing bodies between their last two tick poses, so motion
//! is smooth at any frame rate.
//!
//! the simulated pose never comes from a `Transform`: rapier holds it, and
//! `SyncOut` keeps the last two in the body's entry. this system writes the
//! interpolated pose into the `Transform` and records it as physics' own
//! write, so `SyncIn` doesn't take it for a teleport, and `SyncIn` only ever
//! compares a `Transform` against that record, it never reads a pose from one
//! of a body physics owns unless it is a teleport

use bevy_ecs::prelude::{Entity, Query, Res, ResMut, With};
use bevy_time::{Fixed, Time};
use bevy_transform::components::Transform;

use crate::components::PhysicsBody;
use crate::world::PhysicsWorld;

/// sets each body physics owns to `overstep_fraction` of the way from its
/// previous tick pose to its current one. a `Transform` that something else
/// wrote since physics last did is left alone, so the next tick teleports it
#[allow(
    clippy::needless_pass_by_value,
    reason = "bevy system params are taken by value"
)]
pub fn interpolate(
    time: Res<Time<Fixed>>,
    mut bodies: Query<(Entity, &mut Transform), With<PhysicsBody>>,
    mut world: ResMut<PhysicsWorld>,
) {
    let alpha = time.overstep_fraction().clamp(0.0, 1.0);
    for (entity, mut transform) in &mut bodies {
        let Some(entry) = world.bodies.get_mut(&entity) else {
            continue;
        };
        if !entry.kind.physics_owns_transform() || !entry.written.is_in(&transform) {
            continue;
        }
        let pose = entry.previous.lerp(&entry.current, alpha);
        if !pose.is_in(&transform) {
            pose.write(&mut transform);
        }
        entry.written = pose;
    }
}
