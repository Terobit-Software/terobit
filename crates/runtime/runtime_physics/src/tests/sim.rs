//! bodies and colliders through the sync: landing, teleports, removal, leaks,
//! determinism, the tick cap and interpolation

use std::time::Duration;

use bevy_app::{App, FixedUpdate};
use bevy_ecs::prelude::{Component, Entity, IntoScheduleConfigs, ResMut, Resource, With, World};
use bevy_math::{Quat, Vec3};
use bevy_time::{Fixed, Time, TimePlugin, TimeUpdateStrategy, Virtual};
use bevy_transform::components::Transform;
use runtime_consts::physics::{
    DEFAULT_TICK_RATE, MAX_PHYSICS_TICKS_PER_FRAME, MAX_TICK_RATE, MIN_TICK_RATE,
};

use crate::{
    PhysicsBody, PhysicsCollider, PhysicsPlugin, PhysicsSettings, PhysicsSystems, PhysicsWorld,
};

#[path = "../../examples/common/mod.rs"]
mod scene;

const G: f32 = 9.81;

fn app_with(interpolate: bool) -> App {
    let mut app = App::new();
    app.add_plugins((TimePlugin, PhysicsPlugin { interpolate }));
    app.update();
    app
}

fn app() -> App {
    app_with(false)
}

/// runs `FixedUpdate` `n` times, without the clock
fn tick(app: &mut App, n: u32) {
    for _ in 0..n {
        app.world_mut().run_schedule(FixedUpdate);
    }
}

fn physics(app: &App) -> &PhysicsWorld {
    app.world().resource::<PhysicsWorld>()
}

fn transform(app: &App, entity: Entity) -> Transform {
    *app.world().get::<Transform>(entity).unwrap()
}

fn set_transform(app: &mut App, entity: Entity, f: impl FnOnce(&mut Transform)) {
    f(&mut app.world_mut().get_mut::<Transform>(entity).unwrap());
}

fn rapier_body(app: &App, entity: Entity) -> &rapier3d::prelude::RigidBody {
    let world = physics(app);
    let handle = world.body_handle(entity).unwrap();
    world.rapier().bodies.get(handle).unwrap()
}

fn rapier_translation(app: &App, entity: Entity) -> Vec3 {
    Vec3::from_array(rapier_body(app, entity).translation().to_array())
}

fn teleports(app: &App) -> u32 {
    physics(app).teleports
}

/// a fixed 100 m slab whose top is at y = 0
fn ground(world: &mut World) -> Entity {
    world
        .spawn((
            PhysicsBody::fixed(),
            PhysicsCollider::cuboid(50.0, 0.5, 50.0).unwrap(),
            Transform::from_xyz(0.0, -0.5, 0.0),
        ))
        .id()
}

/// a dynamic 1 m cube at `position`
fn cube(world: &mut World, position: Vec3) -> Entity {
    world
        .spawn((
            PhysicsBody::dynamic(),
            PhysicsCollider::cuboid(0.5, 0.5, 0.5).unwrap(),
            Transform::from_translation(position),
        ))
        .id()
}

/// every map entry names a live entity with the component and a live rapier
/// object whose user data names it back, and rapier holds nothing else
fn assert_consistent(app: &mut App) {
    let world = app.world();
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
        let body = rapier.bodies.get(entry.handle).unwrap();
        assert_eq!(PhysicsWorld::entity_of(body.user_data), Some(*entity));
    }
    for (entity, handle) in &physics.colliders {
        assert!(
            world.get::<PhysicsCollider>(*entity).is_some(),
            "{entity} lost its collider"
        );
        let collider = rapier.colliders.get(*handle).unwrap();
        assert_eq!(PhysicsWorld::entity_of(collider.user_data), Some(*entity));
        // a collider is on its own entity's body, or on none
        let parent = collider.parent();
        assert_eq!(
            parent,
            physics.body_handle(*entity),
            "{entity}'s collider parent"
        );
    }
    let bodies = app
        .world_mut()
        .query_filtered::<(), With<PhysicsBody>>()
        .iter(app.world())
        .count();
    let colliders = app
        .world_mut()
        .query_filtered::<(), With<PhysicsCollider>>()
        .iter(app.world())
        .count();
    let physics = app.world().resource::<PhysicsWorld>();
    assert_eq!(physics.body_count(), bodies, "bodies in the world");
    assert_eq!(
        physics.collider_count(),
        colliders,
        "colliders in the world"
    );
}

#[test]
fn a_dropped_box_lands_on_a_fixed_body_and_sleeps() {
    let mut app = app();
    ground(app.world_mut());
    let cube = cube(app.world_mut(), Vec3::new(0.0, 3.0, 0.0));
    tick(&mut app, 600);
    let landed = transform(&app, cube);
    assert!((landed.translation.y - 0.5).abs() < 0.01, "{landed:?}");
    // the solver lets it slide a few mm as it settles
    assert!(
        landed.translation.x.abs() < 0.01 && landed.translation.z.abs() < 0.01,
        "{landed:?}"
    );
    assert!(landed.rotation.angle_between(Quat::IDENTITY) < 1e-3);
    assert!(rapier_body(&app, cube).is_sleeping());
    // the Transform is the simulated pose exactly
    assert_eq!(landed.translation, rapier_translation(&app, cube));
    assert_eq!(teleports(&app), 0);
    assert_consistent(&mut app);
}

#[test]
fn a_collider_without_a_body_is_a_fixed_floor() {
    let mut app = app();
    let floor = app
        .world_mut()
        .spawn((
            PhysicsCollider::cuboid(50.0, 0.5, 50.0).unwrap(),
            Transform::from_xyz(0.0, 1.5, 0.0),
        ))
        .id();
    let cube = cube(app.world_mut(), Vec3::new(0.0, 5.0, 0.0));
    tick(&mut app, 600);
    assert!((transform(&app, cube).translation.y - 2.5).abs() < 0.01);
    assert_eq!(transform(&app, floor).translation.y, 1.5);
    let handle = physics(&app).collider_handle(floor).unwrap();
    assert!(
        physics(&app)
            .rapier()
            .colliders
            .get(handle)
            .unwrap()
            .parent()
            .is_none()
    );

    // moving its Transform moves it; the cube falls with it once woken
    set_transform(&mut app, floor, |t| t.translation.y = 0.5);
    tick(&mut app, 600);
    let collider = physics(&app).rapier().colliders.get(handle).unwrap();
    assert_eq!(collider.translation().y, 0.5);
    assert!((transform(&app, cube).translation.y - 1.5).abs() < 0.01);
}

#[test]
fn scale_is_ignored_and_kept() {
    let mut app = app();
    ground(app.world_mut());
    let cube = cube(app.world_mut(), Vec3::new(0.0, 3.0, 0.0));
    set_transform(&mut app, cube, |t| t.scale = Vec3::splat(4.0));
    tick(&mut app, 600);
    let landed = transform(&app, cube);
    // the collider decides the size, not the scale
    assert!((landed.translation.y - 0.5).abs() < 0.01);
    assert_eq!(landed.scale, Vec3::splat(4.0));
    // changing only the scale isn't a teleport
    set_transform(&mut app, cube, |t| t.scale = Vec3::ONE);
    tick(&mut app, 1);
    assert_eq!(teleports(&app), 0);
}

#[test]
fn fixed_bodies_never_move_on_their_own() {
    let mut app = app();
    let ground = ground(app.world_mut());
    let cube = cube(app.world_mut(), Vec3::new(0.0, 3.0, 0.0));
    tick(&mut app, 120);
    assert_eq!(transform(&app, ground), Transform::from_xyz(0.0, -0.5, 0.0));
    assert_eq!(rapier_translation(&app, ground), Vec3::new(0.0, -0.5, 0.0));

    // a write moves it, and physics never writes it back
    set_transform(&mut app, ground, |t| t.translation.y = -2.5);
    tick(&mut app, 600);
    assert_eq!(rapier_translation(&app, ground), Vec3::new(0.0, -2.5, 0.0));
    assert_eq!(transform(&app, ground).translation.y, -2.5);
    assert!((transform(&app, cube).translation.y + 1.5).abs() < 0.01);
    assert_eq!(teleports(&app), 0);
}

#[test]
fn a_kinematic_position_body_follows_its_transform() {
    let mut app = app();
    let platform = app
        .world_mut()
        .spawn((
            PhysicsBody::kinematic_position(),
            PhysicsCollider::cuboid(2.0, 0.25, 2.0).unwrap(),
            Transform::from_xyz(0.0, 0.0, 0.0),
        ))
        .id();
    let cube = cube(app.world_mut(), Vec3::new(0.0, 0.75, 0.0));
    tick(&mut app, 30);
    // gravity doesn't move it
    assert_eq!(rapier_translation(&app, platform), Vec3::ZERO);
    assert_eq!(transform(&app, platform).translation, Vec3::ZERO);

    // raise it 1 cm a tick; the cube rides on top
    for i in 1..=60 {
        set_transform(&mut app, platform, |t| t.translation.y = i as f32 * 0.01);
        tick(&mut app, 1);
        assert_eq!(rapier_translation(&app, platform).y, i as f32 * 0.01);
        // physics follows the Transform, it doesn't write it
        assert_eq!(transform(&app, platform).translation.y, i as f32 * 0.01);
    }
    // rapier gave it the velocity of that motion: 1 cm a tick at 60 Hz
    let speed = rapier_body(&app, platform).linvel().y;
    assert!((speed - 0.6).abs() < 1e-3, "{speed}");
    let cube_y = transform(&app, cube).translation.y;
    assert!((cube_y - (0.6 + 0.25 + 0.5)).abs() < 0.02, "{cube_y}");
    assert_eq!(teleports(&app), 0);
}

#[test]
fn a_transform_write_teleports_a_dynamic_body() {
    let mut app = app();
    let cube = cube(app.world_mut(), Vec3::new(0.0, 100.0, 0.0));
    tick(&mut app, 30);
    // the sync's own writes aren't teleports
    assert_eq!(teleports(&app), 0);
    let falling = rapier_body(&app, cube).linvel().y;
    assert!(falling < -4.0, "{falling}");

    let rotation = Quat::from_rotation_y(1.0);
    set_transform(&mut app, cube, |t| {
        t.translation = Vec3::new(5.0, 20.0, -3.0);
        t.rotation = rotation;
    });
    tick(&mut app, 1);
    assert_eq!(teleports(&app), 1);
    let moved = rapier_translation(&app, cube);
    // it moved there, then fell for one tick with the velocity it had
    assert_eq!((moved.x, moved.z), (5.0, -3.0));
    assert!(moved.y < 20.0 && moved.y > 19.8, "{moved}");
    assert!(rapier_body(&app, cube).linvel().y < falling);
    let rapier_rotation = Quat::from_array(rapier_body(&app, cube).rotation().to_array());
    assert!(rapier_rotation.angle_between(rotation) < 1e-5);
    // and the Transform follows from there
    assert_eq!(transform(&app, cube).translation, moved);
    tick(&mut app, 10);
    assert_eq!(teleports(&app), 1);
}

#[test]
fn a_teleport_wakes_a_sleeping_body() {
    let mut app = app();
    ground(app.world_mut());
    let cube = cube(app.world_mut(), Vec3::new(0.0, 0.5, 0.0));
    tick(&mut app, 120);
    assert!(rapier_body(&app, cube).is_sleeping());
    set_transform(&mut app, cube, |t| t.translation.y = 5.0);
    tick(&mut app, 1);
    assert!(!rapier_body(&app, cube).is_sleeping());
    tick(&mut app, 600);
    assert!((transform(&app, cube).translation.y - 0.5).abs() < 0.01);
}

#[test]
fn a_kinematic_velocity_body_is_teleported_like_a_dynamic_one() {
    let mut app = app();
    let body = app
        .world_mut()
        .spawn((
            PhysicsBody::kinematic_velocity(),
            PhysicsCollider::sphere(0.5).unwrap(),
            Transform::from_xyz(0.0, 2.0, 0.0),
        ))
        .id();
    tick(&mut app, 30);
    // no velocity yet (step 3), so it stays, ignoring gravity
    assert_eq!(transform(&app, body).translation, Vec3::new(0.0, 2.0, 0.0));
    set_transform(&mut app, body, |t| t.translation.x = 4.0);
    tick(&mut app, 1);
    assert_eq!(teleports(&app), 1);
    assert_eq!(rapier_translation(&app, body), Vec3::new(4.0, 2.0, 0.0));
}

#[test]
fn a_non_finite_transform_never_reaches_rapier() {
    let mut app = app();
    let cube = cube(app.world_mut(), Vec3::new(0.0, 10.0, 0.0));
    tick(&mut app, 1);
    let before = rapier_translation(&app, cube);
    set_transform(&mut app, cube, |t| t.translation.x = f32::NAN);
    tick(&mut app, 1);
    let after = rapier_translation(&app, cube);
    assert!(after.is_finite());
    assert_eq!(after.x, before.x);
    assert_eq!(teleports(&app), 0);
    // a zero quaternion can't be normalized
    set_transform(&mut app, cube, |t| {
        t.translation = Vec3::ZERO;
        t.rotation = Quat::from_xyzw(0.0, 0.0, 0.0, 0.0);
    });
    tick(&mut app, 1);
    assert!(rapier_translation(&app, cube).is_finite());
    assert_eq!(teleports(&app), 0);
    // a body spawned with one starts at the origin
    let bad = app
        .world_mut()
        .spawn((
            PhysicsBody::dynamic(),
            Transform::from_xyz(f32::INFINITY, 0.0, 0.0),
        ))
        .id();
    tick(&mut app, 1);
    assert!(rapier_translation(&app, bad).is_finite());
}

#[test]
fn changing_a_body_updates_rapier() {
    let mut app = app();
    let cube = cube(app.world_mut(), Vec3::new(0.0, 10.0, 0.0));
    tick(&mut app, 1);
    let floating = PhysicsBody::dynamic().with_gravity_scale(0.0).unwrap();
    app.world_mut().entity_mut(cube).insert(floating);
    tick(&mut app, 1);
    let body = rapier_body(&app, cube);
    assert_eq!(body.gravity_scale(), 0.0);
    let speed = body.linvel().y;
    tick(&mut app, 30);
    // no gravity: it keeps the speed it had
    assert_eq!(rapier_body(&app, cube).linvel().y, speed);

    // dynamic to fixed, and back
    app.world_mut()
        .entity_mut(cube)
        .insert(PhysicsBody::fixed());
    tick(&mut app, 1);
    assert!(rapier_body(&app, cube).is_fixed());
    let at = transform(&app, cube);
    tick(&mut app, 30);
    assert_eq!(transform(&app, cube), at);
    app.world_mut().entity_mut(cube).insert(
        PhysicsBody::dynamic()
            .with_damping(2.0, 3.0)
            .unwrap()
            .with_ccd(true)
            .with_can_sleep(false),
    );
    tick(&mut app, 1);
    let body = rapier_body(&app, cube);
    assert!(body.is_dynamic());
    assert_eq!(body.linear_damping(), 2.0);
    assert_eq!(body.angular_damping(), 3.0);
    assert!(body.is_ccd_enabled());
    assert!(body.activation().normalized_linear_threshold < 0.0);
    // the handle didn't change
    assert_eq!(physics(&app).body_count(), 1);
    assert_eq!(teleports(&app), 0);
    assert_consistent(&mut app);
}

#[test]
fn changing_a_collider_updates_rapier_in_place() {
    let mut app = app();
    let cube = cube(app.world_mut(), Vec3::new(0.0, 10.0, 0.0));
    tick(&mut app, 1);
    let handle = physics(&app).collider_handle(cube).unwrap();
    let ball = PhysicsCollider::sphere(2.0)
        .unwrap()
        .with_density(500.0)
        .unwrap()
        .with_friction(0.1)
        .unwrap()
        .with_restitution(0.9)
        .unwrap()
        .with_sensor(true);
    app.world_mut().entity_mut(cube).insert(ball);
    tick(&mut app, 1);
    assert_eq!(physics(&app).collider_handle(cube), Some(handle));
    let collider = physics(&app).rapier().colliders.get(handle).unwrap();
    assert_eq!(collider.shape().as_ball().map(|b| b.radius), Some(2.0));
    assert_eq!(collider.density(), 500.0);
    assert_eq!(collider.friction(), 0.1);
    assert_eq!(collider.restitution(), 0.9);
    assert!(collider.is_sensor());
    // the mass follows: 500 kg/m³ of a 2 m ball
    let mass = rapier_body(&app, cube).mass();
    let expected = 500.0 * 4.0 / 3.0 * std::f32::consts::PI * 8.0;
    assert!((mass - expected).abs() / expected < 1e-4, "{mass}");
}

#[test]
fn every_shape_is_built() {
    let mut app = app();
    let shapes = [
        PhysicsCollider::cuboid(1.0, 2.0, 3.0).unwrap(),
        PhysicsCollider::sphere(1.0).unwrap(),
        PhysicsCollider::capsule(1.0, 0.5).unwrap(),
        PhysicsCollider::cylinder(1.0, 0.5).unwrap(),
    ];
    let entities: Vec<_> = shapes
        .iter()
        .map(|shape| app.world_mut().spawn(*shape).id())
        .collect();
    tick(&mut app, 1);
    let rapier = physics(&app).rapier();
    let shape = |e: Entity| {
        rapier
            .colliders
            .get(physics(&app).collider_handle(e).unwrap())
            .unwrap()
            .shape()
    };
    let cuboid = shape(entities[0]).as_cuboid().unwrap();
    assert_eq!(cuboid.half_extents.to_array(), [1.0, 2.0, 3.0]);
    assert_eq!(shape(entities[1]).as_ball().unwrap().radius, 1.0);
    let capsule = shape(entities[2]).as_capsule().unwrap();
    assert_eq!((capsule.half_height(), capsule.radius), (1.0, 0.5));
    let cylinder = shape(entities[3]).as_cylinder().unwrap();
    assert_eq!((cylinder.half_height, cylinder.radius), (1.0, 0.5));
}

#[test]
fn collision_groups_decide_what_touches() {
    let mut app = app();
    // the ground is only in group 1
    let floor = ground(app.world_mut());
    let only = |memberships, filter| crate::CollisionGroups {
        memberships,
        filter,
    };
    app.world_mut().entity_mut(floor).insert(
        PhysicsCollider::cuboid(50.0, 0.5, 50.0)
            .unwrap()
            .with_groups(only(0b01, u32::MAX)),
    );
    let ball = |world: &mut World, x, groups| {
        world
            .spawn((
                PhysicsBody::dynamic(),
                PhysicsCollider::sphere(0.5).unwrap().with_groups(groups),
                Transform::from_xyz(x, 2.0, 0.0),
            ))
            .id()
    };
    // touches group 1: lands
    let solid = ball(app.world_mut(), 0.0, only(0b10, 0b01));
    // touches only group 2: falls through
    let ghost = ball(app.world_mut(), 3.0, only(0b10, 0b10));
    tick(&mut app, 120);
    assert!((transform(&app, solid).translation.y - 0.5).abs() < 0.01);
    assert!(transform(&app, ghost).translation.y < -5.0);
}

#[derive(Component)]
struct DespawnMe;

/// despawns marked entities between the sync and the step
fn despawn_marked(world: &mut World) {
    let marked: Vec<Entity> = world
        .query_filtered::<Entity, With<DespawnMe>>()
        .iter(world)
        .collect();
    for entity in marked {
        world.despawn(entity);
    }
}

#[test]
fn despawning_mid_tick_leaves_no_stale_handles() {
    let mut app = app();
    app.add_systems(
        FixedUpdate,
        despawn_marked
            .after(PhysicsSystems::SyncIn)
            .before(PhysicsSystems::Step),
    );
    ground(app.world_mut());
    let gone = cube(app.world_mut(), Vec3::new(0.0, 3.0, 0.0));
    let kept = cube(app.world_mut(), Vec3::new(3.0, 3.0, 0.0));
    tick(&mut app, 10);
    let handle = physics(&app).body_handle(gone).unwrap();
    app.world_mut().entity_mut(gone).insert(DespawnMe);
    tick(&mut app, 1);
    assert!(app.world().get_entity(gone).is_err());
    assert_eq!(physics(&app).body_handle(gone), None);
    assert_eq!(physics(&app).collider_handle(gone), None);
    assert!(physics(&app).rapier().bodies.get(handle).is_none());
    assert_eq!(physics(&app).body_count(), 2);
    assert_eq!(physics(&app).collider_count(), 2);
    tick(&mut app, 600);
    assert!((transform(&app, kept).translation.y - 0.5).abs() < 0.01);
    assert_consistent(&mut app);

    // spawned and despawned before any tick sees it: rapier never hears of it
    let brief = cube(app.world_mut(), Vec3::ZERO);
    app.world_mut().despawn(brief);
    tick(&mut app, 1);
    assert_consistent(&mut app);
}

#[test]
fn removing_just_the_collider_keeps_the_body() {
    let mut app = app();
    ground(app.world_mut());
    let cube = cube(app.world_mut(), Vec3::new(0.0, 0.5, 0.0));
    tick(&mut app, 30);
    let collider = physics(&app).collider_handle(cube).unwrap();
    app.world_mut().entity_mut(cube).remove::<PhysicsCollider>();
    // removed at once, not on the next tick
    assert_eq!(physics(&app).collider_handle(cube), None);
    assert!(physics(&app).rapier().colliders.get(collider).is_none());
    assert!(rapier_body(&app, cube).colliders().is_empty());
    assert_consistent(&mut app);
    // a body without a collider has no mass, so rapier's gravity, a force
    // proportional to mass, doesn't move it
    let at = transform(&app, cube).translation;
    tick(&mut app, 60);
    assert_eq!(rapier_body(&app, cube).mass(), 0.0);
    // only what was left of its resting jitter moves it
    assert!(transform(&app, cube).translation.distance(at) < 1e-4);
    // a new collider gives it mass again, and it falls through the ground it
    // already overlaps... or is pushed out of it; either way it moves
    app.world_mut()
        .entity_mut(cube)
        .insert(PhysicsCollider::sphere(0.5).unwrap());
    tick(&mut app, 1);
    assert!(rapier_body(&app, cube).mass() > 0.0);
    assert_consistent(&mut app);
}

#[test]
fn removing_just_the_body_leaves_a_fixed_collider_where_it_was() {
    let mut app = app();
    ground(app.world_mut());
    let first = cube(app.world_mut(), Vec3::new(0.0, 0.5, 0.0));
    tick(&mut app, 60);
    let resting = transform(&app, first);
    app.world_mut().entity_mut(first).remove::<PhysicsBody>();
    assert_eq!(physics(&app).body_handle(first), None);
    let handle = physics(&app).collider_handle(first).unwrap();
    let collider = physics(&app).rapier().colliders.get(handle).unwrap();
    assert!(collider.parent().is_none());
    assert_eq!(
        Vec3::from_array(collider.translation().to_array()),
        resting.translation
    );
    assert_consistent(&mut app);

    // it holds up a second cube
    let second = cube(app.world_mut(), Vec3::new(0.0, 3.0, 0.0));
    tick(&mut app, 600);
    assert!((transform(&app, second).translation.y - 1.5).abs() < 0.02);
    assert_eq!(transform(&app, first), resting);

    // and a body added back takes it over
    app.world_mut()
        .entity_mut(first)
        .insert(PhysicsBody::dynamic());
    tick(&mut app, 1);
    let body = physics(&app).body_handle(first).unwrap();
    let collider = physics(&app).rapier().colliders.get(handle).unwrap();
    assert_eq!(collider.parent(), Some(body));
    assert_consistent(&mut app);
}

#[test]
fn a_collider_added_before_its_body_joins_it() {
    let mut app = app();
    let entity = app
        .world_mut()
        .spawn((
            PhysicsCollider::sphere(0.5).unwrap(),
            Transform::from_xyz(0.0, 10.0, 0.0),
        ))
        .id();
    tick(&mut app, 5);
    app.world_mut()
        .entity_mut(entity)
        .insert(PhysicsBody::dynamic());
    tick(&mut app, 30);
    assert!(transform(&app, entity).translation.y < 9.0);
    assert!(rapier_body(&app, entity).mass() > 0.0);
    assert_consistent(&mut app);
}

#[test]
fn removals_without_the_plugin_or_twice_dont_panic() {
    // the observers only run with the plugin, and a world without one is fine
    let mut world = World::new();
    let entity = world
        .spawn((
            PhysicsBody::dynamic(),
            PhysicsCollider::sphere(1.0).unwrap(),
        ))
        .id();
    world.despawn(entity);

    let mut app = app();
    let cube = cube(app.world_mut(), Vec3::ZERO);
    tick(&mut app, 1);
    app.world_mut().entity_mut(cube).remove::<PhysicsBody>();
    app.world_mut().entity_mut(cube).remove::<PhysicsBody>();
    app.world_mut().entity_mut(cube).remove::<PhysicsCollider>();
    app.world_mut().despawn(cube);
    tick(&mut app, 1);
    assert_consistent(&mut app);
    assert_eq!(physics(&app).body_count(), 0);
    assert_eq!(physics(&app).collider_count(), 0);
}

#[test]
fn ten_thousand_ticks_of_spawns_and_despawns_leak_nothing() {
    const LIFETIME: usize = 40;
    let mut app = app();
    ground(app.world_mut());
    let mut live = std::collections::VecDeque::new();
    for i in 0..10_000u32 {
        let world = app.world_mut();
        let x = (i % 20) as f32 - 10.0;
        live.push_back(cube(world, Vec3::new(x, 2.0 + (i % 7) as f32, 0.0)));
        if i % 3 == 0 {
            live.push_back(
                world
                    .spawn((
                        PhysicsCollider::sphere(0.25).unwrap(),
                        Transform::from_xyz(x, 0.25, 5.0),
                    ))
                    .id(),
            );
        }
        if i % 5 == 0
            && let Some(&e) = live.get(live.len() / 2)
        {
            world.entity_mut(e).remove::<PhysicsCollider>();
        }
        if i % 7 == 0
            && let Some(&e) = live.get(live.len() / 3)
        {
            world.entity_mut(e).remove::<PhysicsBody>();
        }
        if i % 11 == 0
            && let Some(&e) = live.get(live.len() / 4)
        {
            world.entity_mut(e).insert(PhysicsBody::dynamic());
        }
        while live.len() > LIFETIME {
            if let Some(e) = live.pop_front() {
                world.despawn(e);
            }
        }
        tick(&mut app, 1);
        if i % 1_000 == 0 {
            assert_consistent(&mut app);
        }
    }
    assert_consistent(&mut app);
    // the ground and what is still live, nothing more
    let world = physics(&app);
    assert!(world.body_count() <= LIFETIME + 1, "{}", world.body_count());
    assert!(world.collider_count() <= LIFETIME + 1);
    for entity in live {
        app.world_mut().despawn(entity);
    }
    assert_consistent(&mut app);
    assert_eq!(physics(&app).body_count(), 1);
    assert_eq!(physics(&app).collider_count(), 1);
    assert_eq!(physics(&app).rapier().islands.active_bodies().count(), 0);
}

/// the first `bodies` of the spike scene, `ticks` ticks, then the spike's hash
fn spike_scene_hash(bodies: u32, ticks: u32, interpolate_frames: bool) -> String {
    let mut app = app_with(interpolate_frames);
    let [hx, hy, hz] = scene::GROUND_HALF_EXTENTS;
    app.world_mut().spawn((
        PhysicsBody::fixed(),
        PhysicsCollider::cuboid(hx, hy, hz).unwrap(),
        Transform::from_xyz(0.0, scene::GROUND_Y, 0.0),
    ));
    for body in scene::bodies(bodies) {
        let collider = match body.shape {
            scene::Shape::Cuboid([x, y, z]) => PhysicsCollider::cuboid(x, y, z).unwrap(),
            scene::Shape::Ball(r) => PhysicsCollider::sphere(r).unwrap(),
        };
        app.world_mut().spawn((
            PhysicsBody::dynamic(),
            collider,
            Transform::from_translation(Vec3::from_array(body.position)),
        ));
    }
    if interpolate_frames {
        // whole frames through the clock, so interpolation runs between ticks
        app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(7)));
        app.init_resource::<Ticks>();
        app.add_systems(FixedUpdate, count);
        while app.world().resource::<Ticks>().0 < ticks {
            app.update();
        }
        assert_eq!(app.world().resource::<Ticks>().0, ticks);
    } else {
        tick(&mut app, ticks);
    }
    scene::hash(&physics(&app).rapier().bodies)
}

#[test]
fn two_runs_of_the_same_scene_hash_the_same() {
    let first = spike_scene_hash(200, 240, false);
    let second = spike_scene_hash(200, 240, false);
    assert_eq!(first, second);
    // and the scene isn't trivially still
    assert_ne!(first, spike_scene_hash(200, 1, false));
}

#[derive(Resource, Default)]
struct Ticks(u32);

fn count(mut ticks: ResMut<Ticks>) {
    ticks.0 += 1;
}

/// a timed app counting ticks, fed `frame` per update
fn clocked(frame: Duration, interpolate: bool) -> App {
    let mut app = app_with(interpolate);
    app.insert_resource(TimeUpdateStrategy::ManualDuration(frame));
    app.init_resource::<Ticks>();
    app.add_systems(FixedUpdate, count);
    // the first update with the manual clock only starts it
    app.update();
    app.world_mut().resource_mut::<Ticks>().0 = 0;
    app
}

fn take_ticks(app: &mut App) -> u32 {
    std::mem::take(&mut app.world_mut().resource_mut::<Ticks>().0)
}

#[test]
fn a_stalled_frame_runs_at_most_four_ticks() {
    for rate in [MIN_TICK_RATE, 30, DEFAULT_TICK_RATE, 144, MAX_TICK_RATE] {
        let mut app = clocked(Duration::from_secs(1), false);
        app.world_mut().resource_mut::<PhysicsSettings>().tick_rate = rate;
        app.update();
        take_ticks(&mut app);
        for _ in 0..5 {
            let before = app.world().resource::<Time<Virtual>>().elapsed();
            app.update();
            assert_eq!(
                take_ticks(&mut app),
                MAX_PHYSICS_TICKS_PER_FRAME,
                "{rate} Hz"
            );
            // the rest of the second was dropped: the game slowed down
            let advanced = app.world().resource::<Time<Virtual>>().elapsed() - before;
            let timestep = Duration::from_secs(1) / rate;
            assert_eq!(
                advanced,
                timestep * MAX_PHYSICS_TICKS_PER_FRAME,
                "{rate} Hz"
            );
            // no backlog is carried into the next frame
            assert!(app.world().resource::<Time<Fixed>>().overstep() < timestep);
        }
    }
}

#[test]
fn ordinary_frames_are_not_capped() {
    // 50 ms at 60 Hz is 3 ticks, under the cap: the clock keeps real time
    let mut app = clocked(Duration::from_millis(50), false);
    for _ in 0..20 {
        app.update();
    }
    assert_eq!(take_ticks(&mut app), 60);
    assert_eq!(
        app.world().resource::<Time<Virtual>>().max_delta(),
        Duration::from_secs(1) / DEFAULT_TICK_RATE * MAX_PHYSICS_TICKS_PER_FRAME
    );
}

#[test]
fn the_cap_holds_whichever_plugin_is_added_first() {
    let mut app = App::new();
    app.add_plugins((PhysicsPlugin::default(), TimePlugin));
    assert_eq!(
        app.world().resource::<Time<Virtual>>().max_delta(),
        Duration::from_secs(1) / DEFAULT_TICK_RATE * MAX_PHYSICS_TICKS_PER_FRAME
    );
}

#[test]
fn changing_the_tick_rate_mid_run_keeps_the_world() {
    // 10 ms frames stay under the tick cap at both rates
    let mut app = clocked(Duration::from_millis(10), false);
    let cube = cube(app.world_mut(), Vec3::new(0.0, 1_000.0, 0.0));
    for _ in 0..100 {
        app.update();
    }
    let slow = take_ticks(&mut app);
    assert_eq!(slow, 60);
    let dt = physics(&app).rapier().integration_parameters.dt;
    assert_eq!(dt, (Duration::from_secs(1) / 60).as_secs_f32());

    app.world_mut().resource_mut::<PhysicsSettings>().tick_rate = 120;
    for _ in 0..100 {
        app.update();
    }
    // the part of a 60 Hz tick owed at the switch can make one more
    let fast = take_ticks(&mut app);
    assert!((120..=121).contains(&fast), "{fast}");
    let dt = physics(&app).rapier().integration_parameters.dt;
    assert_eq!(dt, (Duration::from_secs(1) / 120).as_secs_f32());

    // free fall across the switch: v = g t, t the simulated time of every
    // tick at its own rate
    let simulated = slow as f32 / 60.0 + fast as f32 / 120.0;
    let speed = -rapier_body(&app, cube).linvel().y;
    assert!(
        (speed - G * simulated).abs() < 1e-3,
        "{speed} after {simulated} s"
    );
    assert_eq!(teleports(&app), 0);
    assert_consistent(&mut app);
}

#[test]
fn new_gravity_applies_and_bad_gravity_is_kept_out() {
    let mut app = app();
    let cube = cube(app.world_mut(), Vec3::new(0.0, 100.0, 0.0));
    app.world_mut().resource_mut::<PhysicsSettings>().gravity = [0.0, 0.0, 0.0];
    tick(&mut app, 60);
    assert_eq!(rapier_body(&app, cube).linvel().y, 0.0);
    // still and weightless for a second: it fell asleep, and new gravity
    // has to wake it
    assert!(rapier_body(&app, cube).is_sleeping());

    app.world_mut().resource_mut::<PhysicsSettings>().gravity = [1.0, 0.0, 0.0];
    tick(&mut app, 60);
    assert!((rapier_body(&app, cube).linvel().x - 1.0).abs() < 1e-4);

    for bad in [[f32::NAN, 0.0, 0.0], [0.0, -1e6, 0.0]] {
        app.world_mut().resource_mut::<PhysicsSettings>().gravity = bad;
        tick(&mut app, 1);
        assert_eq!(physics(&app).rapier().gravity.to_array(), [1.0, 0.0, 0.0]);
    }
    assert!(rapier_translation(&app, cube).is_finite());
}

#[test]
fn interpolation_draws_between_the_last_two_ticks() {
    // 25 ms frames at 60 Hz: one or two ticks a frame, and a remainder
    let mut app = clocked(Duration::from_millis(25), true);
    let cube = cube(app.world_mut(), Vec3::new(0.0, 100.0, 0.0));
    let mut fractions = Vec::new();
    for _ in 0..40 {
        app.update();
        let alpha = app.world().resource::<Time<Fixed>>().overstep_fraction();
        let (previous, current) = physics(&app).tick_poses(cube).unwrap();
        let drawn = transform(&app, cube);
        let expected = previous.translation.lerp(current.translation, alpha);
        assert_eq!(drawn.translation, expected);
        // falling: strictly between the two, unless right on a tick
        // falling: between the two, give or take lerp's rounding
        if previous != current {
            assert!(drawn.translation.y <= previous.translation.y + 1e-4);
            assert!(drawn.translation.y >= current.translation.y - 1e-4);
        }
        fractions.push(alpha);
    }
    // the frames really did land between ticks
    assert!(
        fractions.iter().any(|&a| a > 0.1 && a < 0.9),
        "{fractions:?}"
    );
    // the drawn pose was never taken for a teleport
    assert_eq!(teleports(&app), 0);
}

#[test]
fn sync_in_never_sees_the_interpolated_pose() {
    // the same scene stepped bare and through interpolated frames: if SyncIn
    // ever fed a drawn pose back into rapier, the states would differ
    let bare = spike_scene_hash(100, 90, false);
    let interpolated = spike_scene_hash(100, 90, true);
    assert_eq!(bare, interpolated);
}

#[test]
fn a_write_survives_interpolation_and_teleports() {
    let mut app = clocked(Duration::from_millis(25), true);
    let cube = cube(app.world_mut(), Vec3::new(0.0, 100.0, 0.0));
    for _ in 0..10 {
        app.update();
    }
    // a module writes it in Update, after this frame's ticks
    set_transform(&mut app, cube, |t| {
        t.translation = Vec3::new(7.0, 50.0, 0.0)
    });
    // the next frame's ticks teleport it before interpolation would run
    app.update();
    assert_eq!(teleports(&app), 1);
    let at = rapier_translation(&app, cube);
    assert!((at.x - 7.0).abs() < 1e-4, "{at}");
    assert!(at.y <= 50.0 && at.y > 49.5, "{at}");
    // nothing smeared from the old pose: both tick poses are at the new one
    let (previous, current) = physics(&app).tick_poses(cube).unwrap();
    assert!((previous.translation.x - 7.0).abs() < 1e-4, "{previous:?}");
    assert!((current.translation.x - 7.0).abs() < 1e-4, "{current:?}");
    assert!((transform(&app, cube).translation.x - 7.0).abs() < 1e-4);
}

#[test]
fn without_interpolation_the_transform_is_the_tick_pose() {
    let mut app = clocked(Duration::from_millis(25), false);
    let cube = cube(app.world_mut(), Vec3::new(0.0, 100.0, 0.0));
    for _ in 0..10 {
        app.update();
        let (_, current) = physics(&app).tick_poses(cube).unwrap();
        assert_eq!(transform(&app, cube).translation, current.translation);
    }
}
