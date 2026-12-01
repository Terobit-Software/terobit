//! the guards against hostile scenes: crowds removed before rapier pairs
//! them, the pair budget, bodies whose state blew up, and the query budget

use std::sync::atomic::AtomicU32;

use bevy_app::{App, FixedUpdate};
use bevy_ecs::prelude::{Entity, On, ResMut, Resource, With, World};
use bevy_math::Vec3;
use bevy_time::TimePlugin;
use bevy_transform::components::Transform;
use rapier3d::prelude::{
    ColliderBuilder, ColliderSet, PairFilterContext, PhysicsHooks, RigidBodySet,
};
use runtime_consts::physics::{MAX_COLLIDER_PAIRS, MAX_POSITION, MAX_RAY_LENGTH};

use crate::guard::{PairBudget, pose_problem};
use crate::{
    CollisionGroups, PhysicsBody, PhysicsCollider, PhysicsPlugin, PhysicsRemoved, PhysicsSettings,
    PhysicsVelocity, PhysicsWorld, QueryBudget, QueryBudgetExhausted, QueryFilterSpec, RayRequest,
    RemovalReason,
};

/// every `PhysicsRemoved`, in order
#[derive(Resource, Default)]
struct Removed(Vec<(Entity, RemovalReason)>);

fn app() -> App {
    let mut app = App::new();
    app.add_plugins((TimePlugin, PhysicsPlugin::default()));
    app.init_resource::<Removed>();
    app.add_observer(|event: On<PhysicsRemoved>, mut removed: ResMut<Removed>| {
        removed.0.push((event.entity, event.reason));
    });
    app.update();
    app
}

fn tick(app: &mut App, n: u32) {
    for _ in 0..n {
        app.world_mut().run_schedule(FixedUpdate);
    }
}

fn physics(app: &App) -> &PhysicsWorld {
    app.world().resource::<PhysicsWorld>()
}

fn removed(app: &App) -> &[(Entity, RemovalReason)] {
    &app.world().resource::<Removed>().0
}

fn cube(world: &mut World, at: Vec3, collider: PhysicsCollider) -> Entity {
    world
        .spawn((
            PhysicsBody::dynamic(),
            collider,
            Transform::from_translation(at),
        ))
        .id()
}

fn unit() -> PhysicsCollider {
    PhysicsCollider::cuboid(0.5, 0.5, 0.5).unwrap()
}

fn ground(world: &mut World) -> Entity {
    world
        .spawn((
            PhysicsBody::fixed(),
            PhysicsCollider::cuboid(100.0, 0.5, 100.0).unwrap(),
            Transform::from_xyz(0.0, -0.5, 0.0),
        ))
        .id()
}

fn bodies_with_physics(app: &mut App) -> usize {
    let world = app.world_mut();
    world
        .query_filtered::<(), With<PhysicsBody>>()
        .iter(world)
        .count()
}

#[test]
fn a_pile_at_one_point_is_removed_before_rapier_pairs_it() {
    let mut app = app();
    let floor = ground(app.world_mut());
    let pile: Vec<Entity> = (0..100)
        .map(|_| cube(app.world_mut(), Vec3::new(0.0, 3.0, 0.0), unit()))
        .collect();
    tick(&mut app, 1);
    // gone from rapier before the step: no pair was ever made
    assert_eq!(physics(&app).body_count(), 1);
    assert_eq!(
        physics(&app).rapier().narrow_phase.contact_pairs().count(),
        0
    );
    // and from the entities, which are still there
    for entity in &pile {
        let entity = app.world().entity(*entity);
        assert!(!entity.contains::<PhysicsBody>());
        assert!(!entity.contains::<PhysicsCollider>());
        assert!(entity.contains::<Transform>());
    }
    assert!(app.world().entity(floor).contains::<PhysicsBody>());
    let got: Vec<Entity> = removed(&app).iter().map(|(e, _)| *e).collect();
    assert_eq!(got, pile, "in spawn order");
    for (_, reason) in removed(&app) {
        assert!(
            matches!(reason, RemovalReason::Crowded { pairs } if *pairs > MAX_COLLIDER_PAIRS),
            "{reason:?}"
        );
    }
    assert_eq!(physics(&app).removals(), 100);
    crate::test_support::assert_consistent(app.world_mut());
    // nothing left to do
    tick(&mut app, 5);
    assert_eq!(removed(&app).len(), 100);
}

#[test]
fn a_packed_block_that_never_sleeps_is_left_alone() {
    let mut app = app();
    ground(app.world_mut());
    // 5 x 5 x 5 touching cubes: each touches up to 26
    for x in 0..5 {
        for y in 0..5 {
            for z in 0..5 {
                app.world_mut().spawn((
                    PhysicsBody::dynamic().with_can_sleep(false),
                    unit(),
                    Transform::from_xyz(x as f32, 0.5 + y as f32, z as f32),
                ));
            }
        }
    }
    tick(&mut app, 30);
    assert!(removed(&app).is_empty(), "{:?}", removed(&app));
    assert_eq!(physics(&app).body_count(), 126);
}

#[test]
fn many_boxes_on_one_floor_are_left_alone() {
    let mut app = app();
    ground(app.world_mut());
    for i in 0..400 {
        let (x, z) = ((i % 20) as f32 * 1.5 - 15.0, (i / 20) as f32 * 1.5 - 15.0);
        cube(app.world_mut(), Vec3::new(x, 0.6, z), unit());
    }
    tick(&mut app, 60);
    assert!(removed(&app).is_empty());
}

#[test]
fn a_big_body_carrying_many_small_ones_is_left_alone() {
    let mut app = app();
    ground(app.world_mut());
    // a 20 m raft under 100 crates: each crate pays for its pair with the
    // raft, the raft for none
    cube(
        app.world_mut(),
        Vec3::new(0.0, 0.5, 0.0),
        PhysicsCollider::cuboid(10.0, 0.5, 10.0).unwrap(),
    );
    for i in 0..100 {
        let (x, z) = ((i % 10) as f32 * 1.6 - 7.5, (i / 10) as f32 * 1.6 - 7.5);
        cube(app.world_mut(), Vec3::new(x, 1.5, z), unit());
    }
    tick(&mut app, 60);
    assert!(removed(&app).is_empty(), "{:?}", removed(&app));
}

#[test]
fn a_pile_that_can_never_touch_is_left_alone() {
    let mut app = app();
    // in no group: rapier would make no pairs
    let none = CollisionGroups {
        memberships: 1,
        filter: 0,
    };
    for _ in 0..50 {
        cube(app.world_mut(), Vec3::ZERO, unit().with_groups(none));
    }
    // velocity kinematic bodies never pair with each other either
    for _ in 0..50 {
        app.world_mut().spawn((
            PhysicsBody::kinematic_velocity(),
            unit(),
            Transform::from_xyz(10.0, 0.0, 0.0),
        ));
    }
    tick(&mut app, 3);
    assert!(removed(&app).is_empty());
}

#[test]
fn a_pile_flown_together_is_removed_the_tick_it_forms() {
    let mut app = app();
    app.world_mut().resource_mut::<PhysicsSettings>().gravity = [0.0; 3];
    app.update();
    // 64 cubes on a ring, all flying at the center at 300 m/s (under
    // rapier's own 400 m/s cap): they meet in one tick
    let speed = 300.0;
    let radius = speed * physics(&app).rapier().integration_parameters.dt;
    for i in 0..64 {
        let angle = i as f32 / 64.0 * std::f32::consts::TAU;
        let dir = Vec3::new(angle.cos(), 0.0, angle.sin());
        app.world_mut().spawn((
            PhysicsBody::dynamic(),
            unit(),
            Transform::from_translation(dir * radius),
            PhysicsVelocity::new((-dir * speed).to_array(), [0.0; 3]).unwrap(),
        ));
    }
    tick(&mut app, 1);
    assert!(removed(&app).is_empty(), "apart on the first tick");
    tick(&mut app, 1);
    assert!(!removed(&app).is_empty(), "gathered on the second");
    // nothing that made it into rapier is in a crowd
    let world = physics(&app);
    for handle in world.colliders.values() {
        let pairs = world
            .rapier()
            .narrow_phase
            .contact_pairs_with(*handle)
            .count();
        assert!(pairs <= MAX_COLLIDER_PAIRS as usize, "{pairs}");
    }
}

#[test]
fn a_body_past_the_bounds_is_removed_and_never_written() {
    let mut app = app();
    app.world_mut().resource_mut::<PhysicsSettings>().gravity = [0.0; 3];
    app.update();
    let start = Vec3::new(MAX_POSITION - 1.0, 0.0, 0.0);
    let body = app
        .world_mut()
        .spawn((
            PhysicsBody::dynamic(),
            unit(),
            Transform::from_translation(start),
            PhysicsVelocity::new([999.0, 0.0, 0.0], [0.0; 3]).unwrap(),
        ))
        .id();
    tick(&mut app, 1);
    assert_eq!(removed(&app), &[(body, RemovalReason::OutOfBounds)]);
    // the last pose written is the one before it left
    let transform = app.world().get::<Transform>(body).unwrap();
    assert_eq!(transform.translation, start);
    assert!(app.world().get::<PhysicsVelocity>(body).is_none());
    assert_eq!(physics(&app).body_count(), 0);
    crate::test_support::assert_consistent(app.world_mut());
}

#[test]
fn a_body_whose_pose_stops_being_finite_is_removed_and_never_written() {
    let mut app = app();
    let a = cube(app.world_mut(), Vec3::new(0.0, 5.0, 0.0), unit());
    let b = app
        .world_mut()
        .spawn((
            PhysicsBody::dynamic(),
            unit(),
            Transform::from_xyz(5.0, 5.0, 0.0),
            PhysicsVelocity::ZERO,
        ))
        .id();
    tick(&mut app, 2);
    let before = *app.world().get::<Transform>(b).unwrap();
    let velocity = *app.world().get::<PhysicsVelocity>(b).unwrap();
    // what a solver blow-up would leave. (rapier zeroes a velocity that
    // isn't finite itself, so the pose is the one to break)
    {
        let mut world = app.world_mut().resource_mut::<PhysicsWorld>();
        let handle = world.body_handle(b).unwrap();
        world
            .rapier
            .bodies
            .get_mut(handle)
            .unwrap()
            .set_translation(rapier3d::math::Vector::new(f32::NAN, 0.0, 0.0), true);
    }
    tick(&mut app, 1);
    assert_eq!(removed(&app), &[(b, RemovalReason::NotFinite)]);
    let after = *app.world().get::<Transform>(b).unwrap();
    assert!(after.translation.is_finite() && after.rotation.is_finite());
    assert_eq!(after, before);
    assert!(app.world().get::<PhysicsBody>(b).is_none());
    assert!(app.world().get::<PhysicsVelocity>(b).is_none());
    assert!(velocity.linear().iter().all(|v| v.is_finite()));
    // the other body is untouched
    assert!(app.world().get::<PhysicsBody>(a).is_some());
    assert_eq!(bodies_with_physics(&mut app), 1);
    crate::test_support::assert_consistent(app.world_mut());
}

#[test]
fn a_transform_past_the_bounds_never_reaches_rapier() {
    let mut app = app();
    let body = cube(
        app.world_mut(),
        Vec3::new(MAX_POSITION * 2.0, 0.0, 0.0),
        unit(),
    );
    tick(&mut app, 1);
    let rb = physics(&app)
        .rapier()
        .bodies
        .get(physics(&app).body_handle(body).unwrap())
        .unwrap();
    assert!(rb.translation().x.abs() <= MAX_POSITION);
}

#[test]
fn pose_problems() {
    let identity = [0.0, 0.0, 0.0, 1.0];
    assert_eq!(pose_problem([0.0; 3], identity), None);
    assert_eq!(
        pose_problem([MAX_POSITION, -MAX_POSITION, 0.0], identity),
        None
    );
    assert_eq!(
        pose_problem([MAX_POSITION * 1.01, 0.0, 0.0], identity),
        Some(RemovalReason::OutOfBounds)
    );
    assert_eq!(
        pose_problem([0.0, f32::INFINITY, 0.0], identity),
        Some(RemovalReason::NotFinite)
    );
    assert_eq!(
        pose_problem([0.0; 3], [f32::NAN, 0.0, 0.0, 1.0]),
        Some(RemovalReason::NotFinite)
    );
}

/// two colliders of radius `r1` and `r2`, in a set rapier's hooks can see
fn two(r1: f32, r2: f32) -> (ColliderSet, [rapier3d::prelude::ColliderHandle; 2]) {
    let mut colliders = ColliderSet::new();
    let a = colliders.insert(ColliderBuilder::ball(r1));
    let b = colliders.insert(ColliderBuilder::ball(r2));
    (colliders, [a, b])
}

fn filter(
    budget: &PairBudget,
    colliders: &ColliderSet,
    a: rapier3d::prelude::ColliderHandle,
    b: rapier3d::prelude::ColliderHandle,
) -> bool {
    let bodies = RigidBodySet::new();
    let context = PairFilterContext {
        bodies: &bodies,
        colliders,
        collider1: a,
        collider2: b,
        rigid_body1: None,
        rigid_body2: None,
    };
    budget.filter_contact_pair(&context).is_some()
}

#[test]
fn the_pair_budget_charges_the_smaller_and_refuses_past_the_cap() {
    let charges: Vec<AtomicU32> = (0..2).map(|_| AtomicU32::new(0)).collect();
    let budget = PairBudget::new(&charges);
    let (colliders, [small, big]) = two(0.5, 5.0);
    // the big one pays nothing: the floor under a thousand boxes
    for _ in 0..MAX_COLLIDER_PAIRS {
        assert!(filter(&budget, &colliders, small, big));
    }
    assert!(
        !filter(&budget, &colliders, big, small),
        "the small one is spent"
    );
    let load = |i: usize| charges[i].load(std::sync::atomic::Ordering::Relaxed);
    assert_eq!(load(big.into_raw_parts().0 as usize), 0);
    assert_eq!(
        load(small.into_raw_parts().0 as usize),
        MAX_COLLIDER_PAIRS + 1
    );

    // the same size: both pay
    let charges: Vec<AtomicU32> = (0..2).map(|_| AtomicU32::new(0)).collect();
    let budget = PairBudget::new(&charges);
    let (colliders, [a, b]) = two(1.0, 1.0);
    assert!(filter(&budget, &colliders, a, b));
    assert_eq!(load_all(&charges), [1, 1]);
    // a slot the table doesn't have is refused
    let empty: Vec<AtomicU32> = Vec::new();
    assert!(!filter(&PairBudget::new(&empty), &colliders, a, b));
}

fn load_all(charges: &[AtomicU32]) -> Vec<u32> {
    charges
        .iter()
        .map(|c| c.load(std::sync::atomic::Ordering::Relaxed))
        .collect()
}

#[test]
fn queries_charge_every_collider_they_reach_and_fail_past_the_budget() {
    let mut app = app();
    // a line of 100 fixed boxes along x, half of them in no group
    for i in 0..100 {
        let mut collider = unit();
        if i % 2 == 1 {
            collider = collider.with_groups(CollisionGroups {
                memberships: 2,
                filter: 2,
            });
        }
        app.world_mut()
            .spawn((collider, Transform::from_xyz(i as f32 * 2.0, 0.0, 0.0)));
    }
    tick(&mut app, 1);
    let ray = RayRequest::new(
        [-5.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        MAX_RAY_LENGTH,
        true,
        QueryFilterSpec {
            groups: CollisionGroups {
                memberships: 1,
                filter: 1,
            },
            ..Default::default()
        },
    )
    .unwrap();
    let physics = physics(&app);
    let mut budget = QueryBudget::new(1_000);
    let hits = physics.raycast_all_within(&ray, &mut budget).unwrap();
    assert_eq!(hits.len(), 50);
    // the filtered out half was reached too
    assert_eq!(budget.remaining(), 900);
    let mut budget = QueryBudget::new(150);
    assert!(physics.raycast_all_within(&ray, &mut budget).is_ok());
    assert_eq!(
        physics.raycast_all_within(&ray, &mut budget),
        Err(QueryBudgetExhausted { remaining: 50 })
    );
    assert_eq!(budget.remaining(), 0);
    // without a budget, as before
    assert_eq!(physics.raycast_all(&ray).len(), 50);
}
