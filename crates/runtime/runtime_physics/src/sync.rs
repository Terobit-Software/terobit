//! moving changes between Bevy and rapier, once per tick: `SyncIn` before the
//! step, `SyncOut` after it, and observers that remove rapier objects the
//! moment their components go.
//!
//! every list of changes is sorted by [`spawn_order`] before it reaches
//! rapier, so the order rapier sees them in, and so its results, is the same
//! on every run of the same build

use bevy_ecs::prelude::{
    Changed, DetectChanges, Entity, On, Query, Ref, Remove, Res, ResMut, With, Without,
};
use bevy_time::{Fixed, Time};
use bevy_transform::components::Transform;
use rapier3d::math::{Pose, Vector};
use rapier3d::prelude::{
    ColliderBuilder, Group, InteractionGroups, InteractionTestMode, LockedAxes as RapierLocks,
    RigidBodyActivation, RigidBodyBuilder, RigidBodyType,
};
use runtime_assets::pack::PhysicsV1;
use tracing::{debug, warn};

use crate::PhysicsSettings;
use crate::components::{BodyKind, ColliderShape, LockedAxes, PhysicsBody, PhysicsCollider};
use crate::world::{BodyEntry, PhysicsWorld, TickPose, user_data};

/// the order rapier is told about entities in: by index, then generation.
/// fresh entities come in the order they were spawned, so the first one
/// spawned gets the first handle. not `Entity`'s own `Ord`, which compares
/// opaque bits that run against spawn order
fn spawn_order(entity: &Entity) -> (u32, u32) {
    (entity.index_u32(), entity.generation().to_bits())
}

fn body_type(kind: BodyKind) -> RigidBodyType {
    match kind {
        BodyKind::Dynamic => RigidBodyType::Dynamic,
        BodyKind::Fixed => RigidBodyType::Fixed,
        BodyKind::KinematicPosition => RigidBodyType::KinematicPositionBased,
        BodyKind::KinematicVelocity => RigidBodyType::KinematicVelocityBased,
    }
}

fn locks(axes: LockedAxes) -> RapierLocks {
    let mut locks = RapierLocks::empty();
    let flags = [
        (axes.translation[0], RapierLocks::TRANSLATION_LOCKED_X),
        (axes.translation[1], RapierLocks::TRANSLATION_LOCKED_Y),
        (axes.translation[2], RapierLocks::TRANSLATION_LOCKED_Z),
        (axes.rotation[0], RapierLocks::ROTATION_LOCKED_X),
        (axes.rotation[1], RapierLocks::ROTATION_LOCKED_Y),
        (axes.rotation[2], RapierLocks::ROTATION_LOCKED_Z),
    ];
    for (locked, flag) in flags {
        locks.set(flag, locked);
    }
    locks
}

fn activation(can_sleep: bool) -> RigidBodyActivation {
    if can_sleep {
        RigidBodyActivation::active()
    } else {
        RigidBodyActivation::cannot_sleep()
    }
}

fn groups(collider: &PhysicsCollider) -> InteractionGroups {
    let groups = collider.groups();
    InteractionGroups::new(
        Group::from_bits_retain(groups.memberships),
        Group::from_bits_retain(groups.filter),
        InteractionTestMode::And,
    )
}

fn collider_builder(collider: &PhysicsCollider) -> ColliderBuilder {
    let builder = match collider.shape() {
        ColliderShape::Cuboid {
            half_extents: [x, y, z],
        } => ColliderBuilder::cuboid(x, y, z),
        ColliderShape::Sphere { radius } => ColliderBuilder::ball(radius),
        ColliderShape::Capsule {
            half_height,
            radius,
        } => ColliderBuilder::capsule_y(half_height, radius),
        ColliderShape::Cylinder {
            half_height,
            radius,
        } => ColliderBuilder::cylinder(half_height, radius),
    };
    builder
        .density(collider.density())
        .friction(collider.friction())
        .restitution(collider.restitution())
        .sensor(collider.sensor())
        .collision_groups(groups(collider))
}

/// the rapier pose of `transform`, or the origin with a warning if it isn't
/// finite. host code wrote a bad `Transform`, and rapier must never see it
fn pose_or_origin(entity: Entity, transform: &Transform) -> Pose {
    TickPose::of(transform).to_rapier().unwrap_or_else(|| {
        warn!("Physics entity {entity} has a Transform that isn't finite, using the origin");
        Pose::IDENTITY
    })
}

/// `PhysicsSettings` into rapier: the gravity when it changes, and the step
/// length every tick from `Time<Fixed>`, so a step is always exactly as long
/// as the tick that runs it, whatever the tick rate was changed to
pub(crate) fn apply_settings(
    settings: Res<PhysicsSettings>,
    time: Res<Time<Fixed>>,
    mut world: ResMut<PhysicsWorld>,
) {
    let dt = time.timestep().as_secs_f32();
    if world.rapier.integration_parameters.dt != dt {
        world.rapier.integration_parameters.dt = dt;
    }
    if !settings.is_changed() {
        return;
    }
    // the resource can be changed by anything, not only a checked manifest
    let checked = PhysicsV1 {
        tick_rate: settings.tick_rate,
        gravity: settings.gravity,
    }
    .validate();
    match checked {
        Ok(()) => {
            let gravity = Vector::from_array(settings.gravity);
            if world.rapier.gravity != gravity {
                world.rapier.gravity = gravity;
                // a sleeping body would otherwise ignore the new gravity
                world.rapier.wake_up_all(true);
            }
        }
        Err(e) => warn!(
            "Physics settings were changed to a gravity that isn't allowed, keeping {:?}: {}",
            world.rapier.gravity.to_array(),
            snafu::Report::from_error(&e)
        ),
    }
}

/// new bodies are added, changed ones updated
pub(crate) fn sync_bodies(
    bodies: Query<(Entity, &PhysicsBody, &Transform), Changed<PhysicsBody>>,
    mut world: ResMut<PhysicsWorld>,
) {
    let mut changed: Vec<_> = bodies.iter().collect();
    if changed.is_empty() {
        return;
    }
    changed.sort_unstable_by_key(|(entity, ..)| spawn_order(entity));
    let world = &mut *world;
    for (entity, body, transform) in changed {
        match world.bodies.get_mut(&entity) {
            Some(entry) => update_body(&mut world.rapier, entry, body),
            None => {
                let pose = pose_or_origin(entity, transform);
                let built = RigidBodyBuilder::new(body_type(body.kind()))
                    .pose(pose)
                    .gravity_scale(body.gravity_scale())
                    .linear_damping(body.linear_damping())
                    .angular_damping(body.angular_damping())
                    .locked_axes(locks(body.locked_axes()))
                    .ccd_enabled(body.ccd())
                    .can_sleep(body.can_sleep())
                    .user_data(user_data(entity));
                let handle = world.rapier.bodies.insert(built);
                // a collider that came first was a fixed one; it joins the body
                if let Some(&collider) = world.colliders.get(&entity) {
                    let rapier = &mut world.rapier;
                    rapier
                        .colliders
                        .set_parent(collider, Some(handle), &mut rapier.bodies);
                    if let Some(collider) = rapier.colliders.get_mut(collider) {
                        collider.set_position_wrt_parent(Pose::IDENTITY);
                    }
                }
                let pose = TickPose::from_rapier(&pose);
                world.bodies.insert(
                    entity,
                    BodyEntry {
                        handle,
                        kind: body.kind(),
                        previous: pose,
                        current: pose,
                        written: TickPose::of(transform),
                    },
                );
            }
        }
    }
}

/// a changed `PhysicsBody` into its rapier body, only the parts that differ
fn update_body(
    rapier: &mut rapier3d::prelude::PhysicsWorld,
    entry: &mut BodyEntry,
    body: &PhysicsBody,
) {
    let Some(rb) = rapier.bodies.get_mut(entry.handle) else {
        return;
    };
    if entry.kind != body.kind() {
        rb.set_body_type(body_type(body.kind()), true);
        entry.kind = body.kind();
        // a body physics now moves starts from where it is
        let pose = TickPose::from_rapier(rb.position());
        entry.previous = pose;
        entry.current = pose;
    }
    if rb.gravity_scale() != body.gravity_scale() {
        rb.set_gravity_scale(body.gravity_scale(), true);
    }
    if rb.linear_damping() != body.linear_damping() {
        rb.set_linear_damping(body.linear_damping());
    }
    if rb.angular_damping() != body.angular_damping() {
        rb.set_angular_damping(body.angular_damping());
    }
    let locked = locks(body.locked_axes());
    if rb.locked_axes() != locked {
        rb.set_locked_axes(locked, true);
    }
    if rb.is_ccd_enabled() != body.ccd() {
        rb.enable_ccd(body.ccd());
    }
    let can_sleep = rb.activation().normalized_linear_threshold >= 0.0;
    if can_sleep != body.can_sleep() {
        *rb.activation_mut() = activation(body.can_sleep());
        rb.wake_up(true);
    }
}

/// new colliders are added, changed ones updated
pub(crate) fn sync_colliders(
    colliders: Query<(Entity, &PhysicsCollider, &Transform), Changed<PhysicsCollider>>,
    mut world: ResMut<PhysicsWorld>,
) {
    let mut changed: Vec<_> = colliders.iter().collect();
    if changed.is_empty() {
        return;
    }
    changed.sort_unstable_by_key(|(entity, ..)| spawn_order(entity));
    let world = &mut *world;
    for (entity, collider, transform) in changed {
        let rapier = &mut world.rapier;
        match world.colliders.get(&entity) {
            Some(&handle) => {
                if let Some(rc) = rapier.colliders.get_mut(handle) {
                    let built = collider_builder(collider).build();
                    rc.set_shape(built.shared_shape().clone());
                    rc.set_density(collider.density());
                    rc.set_friction(collider.friction());
                    rc.set_restitution(collider.restitution());
                    rc.set_sensor(collider.sensor());
                    rc.set_collision_groups(groups(collider));
                }
            }
            None => {
                let builder = collider_builder(collider).user_data(user_data(entity));
                let handle = match world.bodies.get(&entity) {
                    Some(body) => rapier.colliders.insert_with_parent(
                        builder,
                        body.handle,
                        &mut rapier.bodies,
                    ),
                    None => rapier
                        .colliders
                        .insert(builder.position(pose_or_origin(entity, transform))),
                };
                world.colliders.insert(entity, handle);
            }
        }
    }
}

/// bodies whose `Transform` changed since the last tick
type MovedBodies<'w, 's> =
    Query<'w, 's, (Entity, Ref<'static, Transform>), (With<PhysicsBody>, Changed<Transform>)>;

/// colliders without a body whose `Transform` changed since the last tick
type MovedColliders<'w, 's> = Query<
    'w,
    's,
    (Entity, &'static Transform),
    (
        With<PhysicsCollider>,
        Without<PhysicsBody>,
        Changed<Transform>,
    ),
>;

/// `Transform` writes into rapier: a teleport for a body physics owns, a new
/// pose for a fixed body or collider, a target for a kinematic one
pub(crate) fn sync_transforms(
    bodies: MovedBodies,
    colliders: MovedColliders,
    mut world: ResMut<PhysicsWorld>,
) {
    let world = &mut *world;
    let mut moved: Vec<_> = bodies
        .iter()
        .filter(|(entity, transform)| {
            // physics' own writes (the sync and interpolation) aren't moves
            world
                .bodies
                .get(entity)
                .is_some_and(|entry| !entry.written.is_in(transform))
        })
        .collect();
    moved.sort_unstable_by_key(|(entity, _)| spawn_order(entity));
    for (entity, transform) in moved {
        let Some(entry) = world.bodies.get_mut(&entity) else {
            continue;
        };
        let Some(pose) = TickPose::of(&transform).to_rapier() else {
            warn!("Physics body {entity} was given a Transform that isn't finite, ignoring it");
            entry.written = TickPose::of(&transform);
            continue;
        };
        let Some(rb) = world.rapier.bodies.get_mut(entry.handle) else {
            continue;
        };
        match entry.kind {
            BodyKind::KinematicPosition => rb.set_next_kinematic_position(pose),
            BodyKind::Fixed => rb.set_position(pose, true),
            BodyKind::Dynamic | BodyKind::KinematicVelocity => {
                debug!("Physics body {entity} teleported");
                rb.set_position(pose, true);
                // nothing to interpolate across a teleport
                let pose = TickPose::from_rapier(&pose);
                entry.previous = pose;
                entry.current = pose;
                #[cfg(test)]
                {
                    world.teleports += 1;
                }
            }
        }
        entry.written = TickPose::of(&transform);
    }

    let mut moved: Vec<_> = colliders.iter().collect();
    moved.sort_unstable_by_key(|(entity, _)| spawn_order(entity));
    for (entity, transform) in moved {
        let Some(&handle) = world.colliders.get(&entity) else {
            continue;
        };
        let Some(pose) = TickPose::of(transform).to_rapier() else {
            warn!("Physics collider {entity} was given a Transform that isn't finite, ignoring it");
            continue;
        };
        if let Some(rc) = world.rapier.colliders.get_mut(handle) {
            rc.set_position(pose);
        }
    }
}

/// one rapier step. its length was set by [`apply_settings`]
pub(crate) fn step(mut world: ResMut<PhysicsWorld>) {
    world.rapier.step();
}

/// the poses of bodies physics owns into their `Transform`s. a `Transform`
/// that changed since physics last wrote it is left alone: that write is a
/// teleport the next tick applies
pub(crate) fn sync_out(
    mut bodies: Query<(Entity, &mut Transform), With<PhysicsBody>>,
    mut world: ResMut<PhysicsWorld>,
) {
    let world = &mut *world;
    for (entity, mut transform) in &mut bodies {
        let Some(entry) = world.bodies.get_mut(&entity) else {
            continue;
        };
        if !entry.kind.physics_owns_transform() {
            continue;
        }
        let Some(rb) = world.rapier.bodies.get(entry.handle) else {
            continue;
        };
        let pose = TickPose::from_rapier(rb.position());
        entry.previous = entry.current;
        entry.current = pose;
        if !entry.written.is_in(&transform) {
            continue;
        }
        // a sleeping body's pose doesn't change, so it isn't rewritten and
        // doesn't trigger transform propagation
        if !pose.is_in(&transform) {
            pose.write(&mut transform);
        }
        entry.written = pose;
    }
}

/// a `PhysicsBody` was removed or its entity despawned: its rapier body goes
/// now, not on the next tick. a collider on the same entity stays, as a fixed
/// collider where the body was
pub(crate) fn on_body_removed(event: On<Remove<PhysicsBody>>, world: Option<ResMut<PhysicsWorld>>) {
    let Some(mut world) = world else {
        return;
    };
    let entity = event.entity;
    let Some(entry) = world.bodies.remove(&entity) else {
        return;
    };
    world.rapier.remove_body_with_colliders(entry.handle, false);
}

/// a `PhysicsCollider` was removed or its entity despawned: its rapier
/// collider goes now
pub(crate) fn on_collider_removed(
    event: On<Remove<PhysicsCollider>>,
    world: Option<ResMut<PhysicsWorld>>,
) {
    let Some(mut world) = world else {
        return;
    };
    let entity = event.entity;
    let Some(handle) = world.colliders.remove(&entity) else {
        return;
    };
    world.rapier.remove_collider(handle);
}
