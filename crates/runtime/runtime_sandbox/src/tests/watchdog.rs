//! the physics watchdog: a module whose bodies keep every step over budget
//! is warned about, then poisoned and its physics removed; one that only
//! shares the load is not

#![allow(
    clippy::cast_precision_loss,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]

use std::time::Duration;

use bevy::{
    app::{App, FixedUpdate},
    ecs::query::With,
    time::TimePlugin,
    transform::components::Transform,
};
use runtime_consts::sandbox::{PHYSICS_WATCHDOG_POISON_TICKS, PHYSICS_WATCHDOG_WARN_TICKS};
use runtime_physics::{PhysicsBody, PhysicsCollider, PhysicsPlugin};

use crate::{
    RuntimeSandboxPlugin,
    bench_support::{is_poisoned, load_module, probe, spawn_owned, with_module_state},
    owned::ModuleOwned,
    physics_guard::PhysicsWatchdog,
};

/// the sandbox with one probe module, physics, and a watchdog whose budget
/// every step is over
fn app() -> App {
    let mut app = App::new();
    app.add_plugins((TimePlugin, RuntimeSandboxPlugin, PhysicsPlugin::default()));
    load_module(app.world_mut(), "hog", &probe::wat(0).into_bytes());
    app.update();
    app.world_mut().resource_mut::<PhysicsWatchdog>().budget = Duration::ZERO;
    app
}

/// `n` awake bodies in a row, apart, that never sleep
fn bodies(i: usize) -> (PhysicsBody, PhysicsCollider, Transform) {
    (
        PhysicsBody::dynamic().with_can_sleep(false),
        PhysicsCollider::sphere(0.5).unwrap(),
        Transform::from_xyz(i as f32 * 2.0, 10.0, 0.0),
    )
}

fn tick(app: &mut App, n: u32) {
    for _ in 0..n {
        app.world_mut().run_schedule(FixedUpdate);
    }
}

fn module_bodies(app: &mut App) -> usize {
    let world = app.world_mut();
    world
        .query_filtered::<(), (With<ModuleOwned>, With<PhysicsBody>)>()
        .iter(world)
        .count()
}

#[test]
fn a_module_that_keeps_physics_over_budget_is_poisoned_and_loses_its_physics() {
    let mut app = app();
    with_module_state(app.world_mut(), 0, |world, state| {
        spawn_owned(world, state, 20, bodies);
    });
    // a few host bodies: the module still owns most of the load
    for i in 0..5 {
        app.world_mut().spawn(bodies(100 + i));
    }
    tick(&mut app, PHYSICS_WATCHDOG_WARN_TICKS + 1);
    assert_eq!(is_poisoned(app.world(), 0), Some(false), "only warned");
    tick(
        &mut app,
        PHYSICS_WATCHDOG_POISON_TICKS - PHYSICS_WATCHDOG_WARN_TICKS,
    );
    assert_eq!(is_poisoned(app.world(), 0), Some(true));
    assert_eq!(module_bodies(&mut app), 0);
    assert_eq!(app.world().resource::<PhysicsWatchdog>().poisoned.len(), 1);
    // the host's bodies keep theirs
    let world = app.world_mut();
    let host = world
        .query_filtered::<(), With<PhysicsBody>>()
        .iter(world)
        .count();
    assert_eq!(host, 5);
}

#[test]
fn a_module_that_only_shares_the_load_is_not_poisoned() {
    let mut app = app();
    with_module_state(app.world_mut(), 0, |world, state| {
        spawn_owned(world, state, 5, bodies);
    });
    for i in 0..20 {
        app.world_mut().spawn(bodies(100 + i));
    }
    tick(&mut app, PHYSICS_WATCHDOG_POISON_TICKS + 20);
    assert_eq!(is_poisoned(app.world(), 0), Some(false));
    assert_eq!(module_bodies(&mut app), 5);
}

#[test]
fn steps_under_budget_never_trip_it() {
    let mut app = app();
    app.world_mut().resource_mut::<PhysicsWatchdog>().budget = Duration::from_secs(60);
    with_module_state(app.world_mut(), 0, |world, state| {
        spawn_owned(world, state, 20, bodies);
    });
    tick(&mut app, PHYSICS_WATCHDOG_POISON_TICKS + 20);
    assert_eq!(is_poisoned(app.world(), 0), Some(false));
}
