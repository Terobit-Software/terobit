//! velocity, forces and impulses through the sync

#![allow(
    clippy::cast_precision_loss,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]
#![allow(
    clippy::suboptimal_flops,
    reason = "expected values are written as the formula they check"
)]

use bevy_app::{App, FixedUpdate};
use bevy_ecs::prelude::{Entity, World};
use bevy_math::Vec3;
use bevy_time::TimePlugin;
use bevy_transform::components::Transform;
use runtime_consts::physics::{MAX_ANGULAR_SPEED, MAX_LINEAR_SPEED};

use crate::{
    PhysicsBody, PhysicsCollider, PhysicsExternalForce, PhysicsExternalImpulse, PhysicsPlugin,
    PhysicsSettings, PhysicsVelocity, PhysicsWorld, test_support::assert_consistent,
};

const DT: f32 = 1.0 / 60.0;

/// physics with no gravity, so only what a test applies moves anything
fn app() -> App {
    let mut app = App::new();
    app.add_plugins((TimePlugin, PhysicsPlugin::default()));
    app.world_mut().resource_mut::<PhysicsSettings>().gravity = [0.0; 3];
    app.update();
    app
}

fn tick(app: &mut App, n: u32) {
    for _ in 0..n {
        app.world_mut().run_schedule(FixedUpdate);
    }
}

/// a dynamic 1 m cube of density 1, so 1 kg, at the origin
fn cube(world: &mut World) -> Entity {
    world
        .spawn((
            PhysicsBody::dynamic(),
            PhysicsCollider::cuboid(0.5, 0.5, 0.5).unwrap(),
            Transform::default(),
        ))
        .id()
}

fn rapier_linvel(app: &App, entity: Entity) -> Vec3 {
    let physics = app.world().resource::<PhysicsWorld>();
    let body = physics
        .rapier()
        .bodies
        .get(physics.body_handle(entity).unwrap())
        .unwrap();
    Vec3::from_array(body.linvel().to_array())
}

fn rapier_angvel(app: &App, entity: Entity) -> Vec3 {
    let physics = app.world().resource::<PhysicsWorld>();
    let body = physics
        .rapier()
        .bodies
        .get(physics.body_handle(entity).unwrap())
        .unwrap();
    Vec3::from_array(body.angvel().to_array())
}

fn velocity_of(app: &App, entity: Entity) -> PhysicsVelocity {
    *app.world().get::<PhysicsVelocity>(entity).unwrap()
}

fn close(a: Vec3, b: Vec3) -> bool {
    (a - b).length() < 1e-4
}

#[test]
fn a_body_starts_with_its_velocity_and_reports_it_after_each_tick() {
    let mut app = app();
    let velocity = PhysicsVelocity::new([2.0, 0.0, 0.0], [0.0, 1.0, 0.0]).unwrap();
    let entity = cube(app.world_mut());
    app.world_mut().entity_mut(entity).insert(velocity);
    tick(&mut app, 1);
    assert!(close(rapier_linvel(&app, entity), Vec3::X * 2.0));
    let reported = velocity_of(&app, entity);
    assert_eq!(reported.linear(), velocity.linear());
    assert!(close(
        Vec3::from_array(reported.angular()),
        Vec3::from_array(velocity.angular())
    ));
    let x = app.world().get::<Transform>(entity).unwrap().translation.x;
    assert!((x - 2.0 * DT).abs() < 1e-4, "{x}");
}

#[test]
fn physics_writes_the_velocity_back_and_its_own_write_isnt_a_new_one() {
    let mut app = app();
    app.world_mut().resource_mut::<PhysicsSettings>().gravity = [0.0, -10.0, 0.0];
    let entity = cube(app.world_mut());
    app.world_mut()
        .entity_mut(entity)
        .insert(PhysicsVelocity::ZERO);
    tick(&mut app, 10);
    // gravity sped it up, and the component says so
    let falling = velocity_of(&app, entity).linear()[1];
    assert!(
        (falling - -10.0 * DT * 10.0).abs() < 1e-3,
        "{falling} after ten ticks"
    );
    assert!(close(
        rapier_linvel(&app, entity),
        Vec3::from_array(velocity_of(&app, entity).linear())
    ));
    // if SyncIn took the write back as new, it would set what rapier
    // already has, which is harmless, but it would also wake the body every
    // tick. the next ticks keep accelerating from where it was
    tick(&mut app, 10);
    let later = velocity_of(&app, entity).linear()[1];
    assert!((later - -10.0 * DT * 20.0).abs() < 1e-3, "{later}");
}

#[test]
fn a_written_velocity_replaces_rapiers_and_wakes_the_body() {
    let mut app = app();
    let entity = cube(app.world_mut());
    app.world_mut()
        .entity_mut(entity)
        .insert(PhysicsVelocity::ZERO);
    // nothing moves it, so it falls asleep
    tick(&mut app, 200);
    let physics = app.world().resource::<PhysicsWorld>();
    let handle = physics.body_handle(entity).unwrap();
    assert!(physics.rapier().bodies.get(handle).unwrap().is_sleeping());

    *app.world_mut().get_mut::<PhysicsVelocity>(entity).unwrap() =
        PhysicsVelocity::new([0.0, 0.0, -3.0], [0.0; 3]).unwrap();
    tick(&mut app, 1);
    let physics = app.world().resource::<PhysicsWorld>();
    assert!(!physics.rapier().bodies.get(handle).unwrap().is_sleeping());
    assert!(close(rapier_linvel(&app, entity), Vec3::NEG_Z * 3.0));
    assert!(close(
        Vec3::from_array(velocity_of(&app, entity).linear()),
        Vec3::NEG_Z * 3.0
    ));
}

#[test]
fn a_velocity_on_a_kinematic_velocity_body_moves_it() {
    let mut app = app();
    let entity = app
        .world_mut()
        .spawn((
            PhysicsBody::kinematic_velocity(),
            PhysicsVelocity::new([0.0, 1.0, 0.0], [0.0; 3]).unwrap(),
            Transform::default(),
        ))
        .id();
    tick(&mut app, 60);
    let y = app.world().get::<Transform>(entity).unwrap().translation.y;
    assert!((y - 1.0).abs() < 1e-3, "{y}");
}

#[test]
fn a_fixed_body_ignores_a_velocity_and_reports_zero() {
    let mut app = app();
    let entity = app
        .world_mut()
        .spawn((
            PhysicsBody::fixed(),
            PhysicsVelocity::new([5.0, 0.0, 0.0], [0.0; 3]).unwrap(),
            Transform::default(),
        ))
        .id();
    tick(&mut app, 5);
    assert_eq!(velocity_of(&app, entity), PhysicsVelocity::ZERO);
    let x = app.world().get::<Transform>(entity).unwrap().translation.x;
    assert_eq!(x, 0.0);
}

#[test]
fn an_impulse_applies_once_then_resets_to_zero() {
    let mut app = app();
    let entity = cube(app.world_mut());
    tick(&mut app, 1);
    // 1 kg, so 2 N·s is 2 m/s
    app.world_mut()
        .entity_mut(entity)
        .insert(PhysicsExternalImpulse::new([2.0, 0.0, 0.0], [0.0; 3]).unwrap());
    tick(&mut app, 1);
    assert!(close(rapier_linvel(&app, entity), Vec3::X * 2.0));
    assert!(
        app.world()
            .get::<PhysicsExternalImpulse>(entity)
            .unwrap()
            .is_zero()
    );
    // no more pushes: still 2 m/s
    tick(&mut app, 5);
    assert!(close(rapier_linvel(&app, entity), Vec3::X * 2.0));
    // the same value written again pushes again
    *app.world_mut()
        .get_mut::<PhysicsExternalImpulse>(entity)
        .unwrap() = PhysicsExternalImpulse::new([2.0, 0.0, 0.0], [0.0; 3]).unwrap();
    tick(&mut app, 1);
    assert!(close(rapier_linvel(&app, entity), Vec3::X * 4.0));
}

#[test]
fn an_angular_impulse_spins_the_body() {
    let mut app = app();
    let entity = cube(app.world_mut());
    app.world_mut()
        .entity_mut(entity)
        .insert(PhysicsExternalImpulse::new([0.0; 3], [0.0, 1.0, 0.0]).unwrap());
    tick(&mut app, 1);
    let spin = rapier_angvel(&app, entity);
    assert!(spin.y > 0.0 && spin.x == 0.0 && spin.z == 0.0, "{spin}");
}

#[test]
fn an_impulse_with_no_body_is_reset_without_effect() {
    let mut app = app();
    let entity = app
        .world_mut()
        .spawn(PhysicsExternalImpulse::new([1.0, 0.0, 0.0], [0.0; 3]).unwrap())
        .id();
    tick(&mut app, 1);
    assert!(
        app.world()
            .get::<PhysicsExternalImpulse>(entity)
            .unwrap()
            .is_zero()
    );
}

#[test]
fn a_force_applies_every_tick_until_removed() {
    let mut app = app();
    let entity = cube(app.world_mut());
    // 1 N on 1 kg: 1 m/s² for as long as it's there
    app.world_mut()
        .entity_mut(entity)
        .insert(PhysicsExternalForce::new([1.0, 0.0, 0.0], [0.0; 3]).unwrap());
    for ticks in 1..=30 {
        tick(&mut app, 1);
        let speed = rapier_linvel(&app, entity).x;
        assert!(
            (speed - ticks as f32 * DT).abs() < 1e-4,
            "{speed} after {ticks} ticks"
        );
    }
    app.world_mut()
        .entity_mut(entity)
        .remove::<PhysicsExternalForce>();
    let before = rapier_linvel(&app, entity).x;
    tick(&mut app, 10);
    assert!((rapier_linvel(&app, entity).x - before).abs() < 1e-6);
}

#[test]
fn changing_a_force_replaces_it() {
    let mut app = app();
    let entity = cube(app.world_mut());
    app.world_mut()
        .entity_mut(entity)
        .insert(PhysicsExternalForce::new([1.0, 0.0, 0.0], [0.0; 3]).unwrap());
    tick(&mut app, 1);
    *app.world_mut()
        .get_mut::<PhysicsExternalForce>(entity)
        .unwrap() = PhysicsExternalForce::new([-1.0, 0.0, 0.0], [0.0; 3]).unwrap();
    tick(&mut app, 1);
    // +1 then -1: back to rest, not +1 + -1 + 1
    assert!(rapier_linvel(&app, entity).x.abs() < 1e-5);
}

#[test]
fn a_force_on_a_body_added_later_applies() {
    let mut app = app();
    let entity = app
        .world_mut()
        .spawn((
            PhysicsExternalForce::new([0.0, 0.0, 1.0], [0.0; 3]).unwrap(),
            Transform::default(),
        ))
        .id();
    tick(&mut app, 1);
    app.world_mut().entity_mut(entity).insert((
        PhysicsBody::dynamic(),
        PhysicsCollider::cuboid(0.5, 0.5, 0.5).unwrap(),
    ));
    tick(&mut app, 3);
    let speed = rapier_linvel(&app, entity).z;
    assert!((speed - 3.0 * DT).abs() < 1e-4, "{speed}");
}

#[test]
fn a_body_faster_than_the_limit_is_slowed_to_it() {
    let mut app = app();
    let entity = cube(app.world_mut());
    app.world_mut()
        .entity_mut(entity)
        .insert(PhysicsVelocity::new([MAX_LINEAR_SPEED, 0.0, 0.0], [0.0; 3]).unwrap());
    // a force no limit stops pushes it past the speed limit every tick
    app.world_mut().entity_mut(entity).insert(
        PhysicsExternalForce::new([runtime_consts::physics::MAX_FORCE, 0.0, 0.0], [0.0; 3])
            .unwrap(),
    );
    tick(&mut app, 3);
    let reported = velocity_of(&app, entity);
    assert!(Vec3::from_array(reported.linear()).length() <= MAX_LINEAR_SPEED);
    assert!(rapier_linvel(&app, entity).length() <= MAX_LINEAR_SPEED);
    // what physics reported is a velocity a module may write back
    assert_eq!(
        PhysicsVelocity::new(reported.linear(), reported.angular()),
        Ok(reported)
    );
    let spin = rapier_angvel(&app, entity).length();
    assert!(spin <= MAX_ANGULAR_SPEED);
}

#[test]
fn removing_the_body_keeps_the_motion_components_inert() {
    let mut app = app();
    let entity = cube(app.world_mut());
    app.world_mut().entity_mut(entity).insert((
        PhysicsVelocity::new([1.0, 0.0, 0.0], [0.0; 3]).unwrap(),
        PhysicsExternalForce::new([1.0, 0.0, 0.0], [0.0; 3]).unwrap(),
        PhysicsExternalImpulse::new([1.0, 0.0, 0.0], [0.0; 3]).unwrap(),
    ));
    tick(&mut app, 2);
    app.world_mut().entity_mut(entity).remove::<PhysicsBody>();
    tick(&mut app, 2);
    assert_consistent(app.world_mut());
    app.world_mut().entity_mut(entity).despawn();
    tick(&mut app, 1);
    assert_consistent(app.world_mut());
}
