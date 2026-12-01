//! checks for tests, here and in crates that drive physics through their own
//! components (the sandbox). only built for tests and with the
//! `test-support` feature
#![allow(
    clippy::missing_panics_doc,
    reason = "test helper: panicking is how it reports failure"
)]

use bevy_ecs::prelude::{IntoScheduleConfigs, Mut, Resource, Schedule, With, World};
use bevy_time::{Fixed, Time};

use crate::{PhysicsBody, PhysicsCollider, PhysicsSettings, PhysicsWorld, sync};

/// one tick's systems, in the order `PhysicsPlugin` runs them, and `SyncIn`
/// and `SyncOut` on their own
#[derive(Resource)]
struct StepSchedule(Schedule);

#[derive(Resource)]
struct SyncInSchedule(Schedule);

#[derive(Resource)]
struct SyncOutSchedule(Schedule);

/// physics on a bare `World`, without an `App` or the fixed loop: the
/// resources and removal observers `PhysicsPlugin` adds, stepped by
/// [`step`]. for harnesses (the sandbox's fuzzer) that drive worlds by hand.
///
/// with `write_back` off, `SyncOut` and the impulse reset don't run, and
/// neither do the crowd check and removals: rapier still steps and queries
/// see it, but no component changes, for a harness that predicts every
/// component value itself
pub fn add_physics(world: &mut World, write_back: bool) {
    let settings = PhysicsSettings::default();
    world.insert_resource(settings);
    world.insert_resource(Time::<Fixed>::from_duration(settings.timestep()));
    world.init_resource::<PhysicsWorld>();
    world.resource_mut::<PhysicsWorld>().no_removals = !write_back;
    world.add_observer(sync::on_body_removed);
    world.add_observer(sync::on_collider_removed);
    world.add_observer(sync::on_force_removed);
    let mut schedule = Schedule::default();
    schedule.add_systems(
        (
            sync::apply_settings,
            sync::sync_bodies,
            sync::sync_colliders,
            sync::sync_transforms,
            sync::sync_velocities,
            sync::sync_forces,
            sync::sync_impulses,
            sync::step,
        )
            .chain(),
    );
    if write_back {
        schedule.add_systems(
            (sync::sync_out, sync::reset_impulses)
                .chain()
                .after(sync::step),
        );
    }
    world.insert_resource(StepSchedule(schedule));
    let mut sync_in = Schedule::default();
    sync_in.add_systems(
        (
            sync::apply_settings,
            sync::sync_bodies,
            sync::sync_colliders,
            sync::sync_transforms,
            sync::sync_velocities,
            sync::sync_forces,
            sync::sync_impulses,
        )
            .chain(),
    );
    world.insert_resource(SyncInSchedule(sync_in));
    let mut sync_out = Schedule::default();
    sync_out.add_systems((sync::sync_out, sync::reset_impulses).chain());
    world.insert_resource(SyncOutSchedule(sync_out));
}

/// `SyncIn` alone on a world [`add_physics`] set up, for benches
pub fn sync_in(world: &mut World) {
    if world.contains_resource::<SyncInSchedule>() {
        world.resource_scope(|world, mut schedule: Mut<SyncInSchedule>| schedule.0.run(world));
    }
}

/// `SyncOut` alone on a world [`add_physics`] set up, for benches
pub fn sync_out(world: &mut World) {
    if world.contains_resource::<SyncOutSchedule>() {
        world.resource_scope(|world, mut schedule: Mut<SyncOutSchedule>| schedule.0.run(world));
    }
}

/// the rapier step alone, without the crowd check or contact collection,
/// for benches comparing against it
pub fn rapier_step(world: &mut World) {
    world.resource_mut::<PhysicsWorld>().rapier.step();
}

/// one physics tick on a world [`add_physics`] set up; nothing otherwise
pub fn step(world: &mut World) {
    if !world.contains_resource::<StepSchedule>() {
        return;
    }
    world.resource_scope(|world, mut schedule: Mut<StepSchedule>| schedule.0.run(world));
}

/// panics unless every map entry names a live entity with the component and
/// a live rapier object whose user data names it back, and rapier and the
/// world hold nothing else
pub fn assert_consistent(world: &mut World) {
    let bodies = world
        .query_filtered::<(), With<PhysicsBody>>()
        .iter(world)
        .count();
    let colliders = world
        .query_filtered::<(), With<PhysicsCollider>>()
        .iter(world)
        .count();
    let physics = world.resource::<PhysicsWorld>();
    let rapier = physics.rapier();
    assert_eq!(rapier.bodies.len(), physics.body_count(), "rapier bodies");
    assert_eq!(
        rapier.colliders.len(),
        physics.collider_count(),
        "rapier colliders"
    );
    for (entity, entry) in &physics.bodies {
        assert!(
            world.get::<PhysicsBody>(*entity).is_some(),
            "{entity} lost its body"
        );
        let body = rapier
            .bodies
            .get(entry.handle)
            .unwrap_or_else(|| panic!("{entity}'s rapier body is gone"));
        assert_eq!(PhysicsWorld::entity_of(body.user_data), Some(*entity));
    }
    for (entity, handle) in &physics.colliders {
        assert!(
            world.get::<PhysicsCollider>(*entity).is_some(),
            "{entity} lost its collider"
        );
        let collider = rapier
            .colliders
            .get(*handle)
            .unwrap_or_else(|| panic!("{entity}'s rapier collider is gone"));
        assert_eq!(PhysicsWorld::entity_of(collider.user_data), Some(*entity));
        // a collider is on its own entity's body, or on none
        assert_eq!(
            collider.parent(),
            physics.body_handle(*entity),
            "{entity}'s collider parent"
        );
    }
    assert_eq!(physics.body_count(), bodies, "bodies in the world");
    assert_eq!(
        physics.collider_count(),
        colliders,
        "colliders in the world"
    );
}
