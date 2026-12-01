//! moving changes between Bevy and rapier, once per tick: `SyncIn` before the
//! step, `SyncOut` after it, and observers that remove rapier objects the
//! moment their components go.
//!
//! every list of changes is sorted by spawn order (entity index, then
//! generation) before it reaches rapier, so fresh entities get handles in
//! the order they were spawned, and the order rapier sees them in, and so
//! its results, is the same on every run of the same build. not `Entity`'s
//! own `Ord`, which compares opaque bits that run against spawn order

use std::time::Instant;

use bevy_ecs::prelude::{
    Added, Changed, Commands, DetectChanges, DetectChangesMut, Entity, On, Or, Query, Ref, Remove,
    Res, ResMut, With, Without,
};
use bevy_time::{Fixed, Time};
use bevy_transform::components::Transform;
use rapier3d::{
    math::{Pose, Vector},
    prelude::{
        ActiveEvents, ColliderBuilder, Group, InteractionGroups, InteractionTestMode,
        LockedAxes as RapierLocks, RigidBodyActivation, RigidBodyBuilder, RigidBodyType,
    },
};
use runtime_assets::pack::PhysicsV1;
use runtime_consts::physics::{MAX_ANGULAR_SPEED, MAX_LINEAR_SPEED};
use tracing::{debug, warn};

use crate::{
    components::{
        BodyKind, LockedAxes, PhysicsBody, PhysicsCollider, PhysicsExternalForce,
        PhysicsExternalImpulse, PhysicsVelocity,
    },
    contacts::{spawn_order, Collector, RemovedCollider},
    guard::{pose_problem, remove_from_physics, RemovalReason},
    world::{user_data, BodyEntry, PhysicsWorld, TickPose},
    PhysicsSettings,
};

const fn body_type(kind: BodyKind) -> RigidBodyType {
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

const fn groups(collider: &PhysicsCollider) -> InteractionGroups {
    let groups = collider.groups();
    InteractionGroups::new(
        Group::from_bits_retain(groups.memberships),
        Group::from_bits_retain(groups.filter),
        InteractionTestMode::And,
    )
}

/// rapier's event flags for a collider: collision events (sensors too) when
/// it reports them, nothing otherwise
pub const fn active_events(collider: &PhysicsCollider) -> ActiveEvents {
    if collider.report_events() {
        ActiveEvents::COLLISION_EVENTS
    } else {
        ActiveEvents::empty()
    }
}

fn collider_builder(collider: &PhysicsCollider) -> ColliderBuilder {
    let builder = ColliderBuilder::new(crate::query::shared_shape(collider.shape()));
    builder
        .density(collider.density())
        .friction(collider.friction())
        .restitution(collider.restitution())
        .sensor(collider.sensor())
        .collision_groups(groups(collider))
        .active_events(active_events(collider))
}

/// the rapier pose of `transform`, or the origin with a warning if it isn't
/// finite or is past `MAX_POSITION`. rapier must never see it
fn pose_or_origin(entity: Entity, transform: &Transform) -> Pose {
    TickPose::of(transform).to_rapier().unwrap_or_else(|| {
        warn!("Physics entity {entity} has a Transform that isn't finite or is out of bounds, using the origin");
        Pose::IDENTITY
    })
}

/// `PhysicsSettings` into rapier: the gravity when it changes, and the step
/// length every tick from `Time<Fixed>`, so a step is always exactly as long
/// as the tick that runs it, whatever the tick rate was changed to
#[allow(
    clippy::needless_pass_by_value,
    reason = "bevy system params are taken by value"
)]
#[allow(
    clippy::float_cmp,
    reason = "exact: only a changed value is pushed to rapier"
)]
pub fn apply_settings(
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
pub fn sync_bodies(
    bodies: Query<(Entity, &PhysicsBody, &Transform), Changed<PhysicsBody>>,
    mut world: ResMut<PhysicsWorld>,
) {
    let mut changed: Vec<_> = bodies.iter().collect();
    if changed.is_empty() {
        return;
    }
    changed.sort_unstable_by_key(|(entity, ..)| spawn_order(*entity));
    let world = &mut *world;
    world.crowd.dirty = true;
    for (entity, body, transform) in changed {
        if let Some(entry) = world.bodies.get_mut(&entity) {
            update_body(&mut world.rapier, entry, body);
        } else {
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
                    velocity: None,
                },
            );
        }
    }
}

/// a changed `PhysicsBody` into its rapier body, only the parts that differ
#[allow(
    clippy::float_cmp,
    reason = "exact: only a changed value is pushed to rapier"
)]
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
pub fn sync_colliders(
    colliders: Query<(Entity, &PhysicsCollider, &Transform), Changed<PhysicsCollider>>,
    mut world: ResMut<PhysicsWorld>,
) {
    let mut changed: Vec<_> = colliders.iter().collect();
    if changed.is_empty() {
        return;
    }
    changed.sort_unstable_by_key(|(entity, ..)| spawn_order(*entity));
    let world = &mut *world;
    world.crowd.dirty = true;
    for (entity, collider, transform) in changed {
        let rapier = &mut world.rapier;
        if let Some(&handle) = world.colliders.get(&entity) {
            if let Some(rc) = rapier.colliders.get_mut(handle) {
                let built = collider_builder(collider).build();
                rc.set_shape(built.shared_shape().clone());
                rc.set_density(collider.density());
                rc.set_friction(collider.friction());
                rc.set_restitution(collider.restitution());
                rc.set_sensor(collider.sensor());
                rc.set_collision_groups(groups(collider));
                rc.set_active_events(active_events(collider));
            }
        } else {
            let builder = collider_builder(collider).user_data(user_data(entity));
            let handle = match world.bodies.get(&entity) {
                Some(body) => {
                    rapier
                        .colliders
                        .insert_with_parent(builder, body.handle, &mut rapier.bodies)
                }
                None => rapier
                    .colliders
                    .insert(builder.position(pose_or_origin(entity, transform))),
            };
            world.colliders.insert(entity, handle);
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
pub fn sync_transforms(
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
    moved.sort_unstable_by_key(|(entity, _)| spawn_order(*entity));
    for (entity, transform) in moved {
        let Some(entry) = world.bodies.get_mut(&entity) else {
            continue;
        };
        let Some(pose) = TickPose::of(&transform).to_rapier() else {
            warn!(
                "Physics body {entity} was given a Transform that isn't finite or is out of bounds, ignoring it"
            );
            entry.written = TickPose::of(&transform);
            continue;
        };
        let Some(rb) = world.rapier.bodies.get_mut(entry.handle) else {
            continue;
        };
        match entry.kind {
            BodyKind::KinematicPosition => rb.set_next_kinematic_position(pose),
            BodyKind::Fixed => {
                rb.set_position(pose, true);
                world.crowd.dirty = true;
            }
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
    moved.sort_unstable_by_key(|(entity, _)| spawn_order(*entity));
    for (entity, transform) in moved {
        let Some(&handle) = world.colliders.get(&entity) else {
            continue;
        };
        let Some(pose) = TickPose::of(transform).to_rapier() else {
            warn!(
                "Physics collider {entity} was given a Transform that isn't finite or is out of bounds, ignoring it"
            );
            continue;
        };
        if let Some(rc) = world.rapier.colliders.get_mut(handle) {
            rc.set_position(pose);
            world.crowd.dirty = true;
        }
    }
}

/// bodies whose velocity was written, or that were just added
type WrittenVelocities<'w, 's> = Query<
    'w,
    's,
    (Entity, &'static PhysicsVelocity),
    (
        With<PhysicsBody>,
        Or<(Changed<PhysicsVelocity>, Added<PhysicsBody>)>,
    ),
>;

/// bodies whose force changed, or whose body was added or changed
type ChangedForces<'w, 's> = Query<
    'w,
    's,
    (Entity, &'static PhysicsExternalForce),
    (
        With<PhysicsBody>,
        Or<(Changed<PhysicsExternalForce>, Changed<PhysicsBody>)>,
    ),
>;

/// bodies whose impulse was written, or that were just added
type WrittenImpulses<'w, 's> = Query<
    'w,
    's,
    (Entity, &'static PhysicsExternalImpulse),
    (
        With<PhysicsBody>,
        Or<(Changed<PhysicsExternalImpulse>, Added<PhysicsBody>)>,
    ),
>;

/// velocities written since physics last wrote them into rapier, waking the
/// body. a body added this tick takes the velocity its entity already has
pub fn sync_velocities(velocities: WrittenVelocities, mut world: ResMut<PhysicsWorld>) {
    let mut changed: Vec<_> = velocities.iter().collect();
    if changed.is_empty() {
        return;
    }
    changed.sort_unstable_by_key(|(entity, _)| spawn_order(*entity));
    let world = &mut *world;
    for (entity, velocity) in changed {
        let Some(entry) = world.bodies.get_mut(&entity) else {
            continue;
        };
        // physics' own write back isn't a new velocity
        if entry.velocity == Some(*velocity) {
            continue;
        }
        entry.velocity = Some(*velocity);
        if let Some(rb) = world.rapier.bodies.get_mut(entry.handle) {
            // rapier ignores both on fixed and position-kinematic bodies
            rb.set_linvel(Vector::from_array(velocity.linear()), true);
            rb.set_angvel(Vector::from_array(velocity.angular()), true);
        }
    }
}

/// forces into rapier, which keeps applying them every step until they are
/// replaced: a changed force, or one on a body that was just added or
/// changed kind. removal is [`on_force_removed`]
pub fn sync_forces(forces: ChangedForces, mut world: ResMut<PhysicsWorld>) {
    let mut changed: Vec<_> = forces.iter().collect();
    if changed.is_empty() {
        return;
    }
    changed.sort_unstable_by_key(|(entity, _)| spawn_order(*entity));
    let world = &mut *world;
    for (entity, force) in changed {
        let Some(entry) = world.bodies.get(&entity) else {
            continue;
        };
        if let Some(rb) = world.rapier.bodies.get_mut(entry.handle) {
            rb.reset_forces(false);
            rb.reset_torques(false);
            // only a dynamic body takes them, and a non-zero one wakes it
            rb.add_force(Vector::from_array(force.force()), true);
            rb.add_torque(Vector::from_array(force.torque()), true);
        }
    }
}

/// impulses written since the last tick, applied once. [`reset_impulses`]
/// sets them back to zero after the step
pub fn sync_impulses(impulses: WrittenImpulses, mut world: ResMut<PhysicsWorld>) {
    let mut changed: Vec<_> = impulses
        .iter()
        .filter(|(_, impulse)| !impulse.is_zero())
        .collect();
    if changed.is_empty() {
        return;
    }
    changed.sort_unstable_by_key(|(entity, _)| spawn_order(*entity));
    let world = &mut *world;
    for (entity, impulse) in changed {
        let Some(entry) = world.bodies.get(&entity) else {
            continue;
        };
        if let Some(rb) = world.rapier.bodies.get_mut(entry.handle) {
            rb.apply_impulse(Vector::from_array(impulse.linear()), true);
            rb.apply_torque_impulse(Vector::from_array(impulse.angular()), true);
        }
    }
}

/// one rapier step. its length was set by [`apply_settings`]. the last
/// tick's contact events are replaced by this one's. the crowd check runs
/// first, and colliders rapier paired past `MAX_COLLIDER_PAIRS` anyway are
/// removed from physics after the step
pub fn step(mut world: ResMut<PhysicsWorld>, mut commands: Commands) {
    let world = &mut *world;
    // a crowd never reaches the broad phase
    #[cfg(test)]
    let skip = world.no_removals || world.skip_crowd_check;
    #[cfg(not(test))]
    let skip = world.no_removals;
    let crowds = if skip { Vec::new() } else { world.crowds() };
    let mut crowded: Vec<_> = crowds
        .into_iter()
        .filter_map(|(handle, pairs)| {
            let collider = world.rapier.colliders.get(handle)?;
            Some((PhysicsWorld::entity_of(collider.user_data)?, pairs))
        })
        .collect();
    crowded.sort_unstable_by_key(|(entity, _)| spawn_order(*entity));
    for (entity, pairs) in crowded {
        remove_from_physics(
            world,
            &mut commands,
            entity,
            RemovalReason::Crowded { pairs },
        );
    }
    let collector = Collector::new(&world.removed_colliders);
    let started = Instant::now();
    world.rapier.step_with_events(&(), &collector);
    world.last_step = started.elapsed();
    let (events, dropped) = collector.finish();
    // their stops were reported in this step
    world.removed_colliders.clear();
    if dropped > 0 {
        warn!(
            "Physics had {} contact events this tick, dropping the last {dropped}",
            events.len() as u64 + u64::from(dropped)
        );
    }
    world.contact_events = events;
    world.contact_events_dropped = dropped;
    world.steps = world.steps.wrapping_add(1);
    if world.no_removals {
        return;
    }
    for (entity, pairs) in world.crowded() {
        remove_from_physics(
            world,
            &mut commands,
            entity,
            RemovalReason::Crowded { pairs },
        );
    }
}

/// `v` with its length at most `max`. scaled a hair under `max`, so
/// rounding never leaves it just over. `v` is finite
fn clamp_length(v: Vector, max: f32) -> Vector {
    let length = v.length();
    if length <= max {
        v
    } else {
        v * (max / length * 0.999_99)
    }
}

/// after the step: every body's speed clamped to the limits, the poses of
/// bodies physics owns into their `Transform`s, and every body's velocity
/// into its `PhysicsVelocity`. a `Transform` that changed since physics last
/// wrote it is left alone: that write is a teleport the next tick applies.
///
/// a body whose pose or velocity isn't finite, or whose pose is past
/// `MAX_POSITION`, is removed from physics instead, and nothing of it is
/// written
pub fn sync_out(
    mut bodies: Query<(Entity, &mut Transform, Option<&mut PhysicsVelocity>), With<PhysicsBody>>,
    mut world: ResMut<PhysicsWorld>,
    mut commands: Commands,
) {
    let world = &mut *world;
    let mut broken = Vec::new();
    for (entity, mut transform, velocity) in &mut bodies {
        let Some(entry) = world.bodies.get_mut(&entity) else {
            continue;
        };
        let Some(rb) = world.rapier.bodies.get_mut(entry.handle) else {
            continue;
        };
        let pose = TickPose::from_rapier(rb.position());
        let problem =
            pose_problem(pose.translation.to_array(), pose.rotation.to_array()).or_else(|| {
                (!rb.linvel().is_finite() || !rb.angvel().is_finite())
                    .then_some(RemovalReason::NotFinite)
            });
        if let Some(problem) = problem {
            broken.push((entity, problem));
            continue;
        }
        // rapier has no speed limit; a body past ours is slowed to it, so
        // every velocity a module reads is one it could write back
        let linear = clamp_length(rb.linvel(), MAX_LINEAR_SPEED);
        let angular = clamp_length(rb.angvel(), MAX_ANGULAR_SPEED);
        if linear != rb.linvel() {
            warn!("Physics body {entity} went faster than {MAX_LINEAR_SPEED} m/s, slowing it");
            rb.set_linvel(linear, false);
        }
        if angular != rb.angvel() {
            warn!("Physics body {entity} spun faster than {MAX_ANGULAR_SPEED} rad/s, slowing it");
            rb.set_angvel(angular, false);
        }
        if let Some(mut velocity) = velocity {
            let now = PhysicsVelocity::from_sync(linear.to_array(), angular.to_array());
            // a sleeping body's velocity doesn't change, so it isn't rewritten
            velocity.set_if_neq(now);
            entry.velocity = Some(now);
        }

        if !entry.kind.physics_owns_transform() {
            continue;
        }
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
    // in spawn order, so the warnings and events come out the same each run
    broken.sort_unstable_by_key(|(entity, _)| spawn_order(*entity));
    for (entity, reason) in broken {
        remove_from_physics(world, &mut commands, entity, reason);
    }
}

/// every impulse back to zero once a tick has applied it, on any entity
pub fn reset_impulses(mut impulses: Query<&mut PhysicsExternalImpulse>) {
    for mut impulse in &mut impulses {
        impulse.set_if_neq(PhysicsExternalImpulse::ZERO);
    }
}

/// a `PhysicsBody` was removed or its entity despawned: its rapier body goes
/// now, not on the next tick. a collider on the same entity stays, as a fixed
/// collider where the body was
#[allow(
    clippy::needless_pass_by_value,
    reason = "bevy system params are taken by value"
)]
pub fn on_body_removed(event: On<Remove<PhysicsBody>>, world: Option<ResMut<PhysicsWorld>>) {
    let Some(mut world) = world else {
        return;
    };
    let entity = event.entity;
    let Some(entry) = world.bodies.remove(&entity) else {
        return;
    };
    world.rapier.remove_body_with_colliders(entry.handle, false);
    world.crowd.dirty = true;
}

/// a `PhysicsCollider` was removed or its entity despawned: its rapier
/// collider goes now
#[allow(
    clippy::needless_pass_by_value,
    reason = "bevy system params are taken by value"
)]
pub fn on_collider_removed(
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
    world.crowd.dirty = true;
    // the stop for anything it was touching comes in the next step, when it
    // is gone from rapier
    if let Some(removed) = world.rapier.remove_collider(handle) {
        let reports = removed
            .active_events()
            .contains(ActiveEvents::COLLISION_EVENTS);
        world
            .removed_colliders
            .insert(handle, RemovedCollider { entity, reports });
    }
}

/// a `PhysicsExternalForce` was removed: the body stops feeling it now
#[allow(
    clippy::needless_pass_by_value,
    reason = "bevy system params are taken by value"
)]
pub fn on_force_removed(
    event: On<Remove<PhysicsExternalForce>>,
    world: Option<ResMut<PhysicsWorld>>,
) {
    let Some(mut world) = world else {
        return;
    };
    let world = &mut *world;
    let Some(entry) = world.bodies.get(&event.entity) else {
        return;
    };
    if let Some(rb) = world.rapier.bodies.get_mut(entry.handle) {
        rb.reset_forces(true);
        rb.reset_torques(true);
    }
}
