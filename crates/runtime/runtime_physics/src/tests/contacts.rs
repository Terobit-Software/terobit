//! contact and sensor events: start and stop, sensors, removal mid-contact,
//! the opt-in flag, the order and the cap

#![allow(
    clippy::cast_precision_loss,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]
#![allow(
    clippy::suboptimal_flops,
    reason = "expected values are written as the formula they check"
)]

use std::collections::HashMap;

use bevy_app::{App, FixedUpdate};
use bevy_ecs::prelude::{Entity, World};
use bevy_time::TimePlugin;
use bevy_transform::components::Transform;
use rapier3d::prelude::{
    ColliderHandle, ColliderSet, CollisionEvent, CollisionEventFlags, EventHandler, RigidBodySet,
};
use runtime_consts::physics::MAX_CONTACT_EVENTS_PER_TICK;

use crate::contacts::{Collector, RemovedCollider};
use crate::{
    ContactEvent, ContactKind, PhysicsBody, PhysicsCollider, PhysicsExternalImpulse, PhysicsPlugin,
    PhysicsVelocity, PhysicsWorld,
};

fn app() -> App {
    let mut app = App::new();
    app.add_plugins((TimePlugin, PhysicsPlugin::default()));
    app.update();
    app
}

fn physics(app: &App) -> &PhysicsWorld {
    app.world().resource::<PhysicsWorld>()
}

/// runs `n` ticks, returning every tick's events in order
fn run(app: &mut App, n: u32) -> Vec<ContactEvent> {
    let mut all = Vec::new();
    for _ in 0..n {
        app.world_mut().run_schedule(FixedUpdate);
        all.extend_from_slice(physics(app).contact_events());
    }
    all
}

/// a fixed 20 x 1 x 20 m slab, its top at y = 0.5
fn ground(world: &mut World, report: bool) -> Entity {
    world
        .spawn((
            PhysicsCollider::cuboid(10.0, 0.5, 10.0)
                .unwrap()
                .with_report_events(report),
            Transform::from_xyz(0.0, 0.0, 0.0),
        ))
        .id()
}

/// a dynamic 1 m cube at `at`
fn cube(world: &mut World, at: [f32; 3], report: bool) -> Entity {
    world
        .spawn((
            PhysicsBody::dynamic(),
            PhysicsCollider::cuboid(0.5, 0.5, 0.5)
                .unwrap()
                .with_report_events(report),
            Transform::from_xyz(at[0], at[1], at[2]),
        ))
        .id()
}

fn kinds(events: &[ContactEvent]) -> Vec<ContactKind> {
    events.iter().map(|e| e.kind).collect()
}

#[test]
fn a_landing_cube_starts_once_and_rests_quietly() {
    let mut app = app();
    let floor = ground(app.world_mut(), false);
    let falling = cube(app.world_mut(), [0.0, 3.0, 0.0], true);

    let events = run(&mut app, 120);
    assert_eq!(kinds(&events), [ContactKind::Started], "{events:?}");
    let started = events[0];
    // the floor was spawned first
    assert_eq!((started.a, started.b), (floor, falling));
    assert_eq!((started.a_reports, started.b_reports), (false, true));
    assert!(!started.sensor && !started.removed);
    let contact = started.contact.expect("a solid start has a point");
    // from the floor toward the cube, near the floor's top
    assert!(contact.normal[1] > 0.99, "{contact:?}");
    assert!((contact.point[1] - 0.5).abs() < 0.1, "{contact:?}");

    // resting makes nothing, however long
    assert_eq!(run(&mut app, 300), [] as [crate::contacts::ContactEvent; 0]);

    // knocked off the floor upward: one stop, no point
    app.world_mut()
        .entity_mut(falling)
        .insert(PhysicsExternalImpulse::new([0.0, 20.0, 0.0], [0.0; 3]).unwrap());
    let events = run(&mut app, 10);
    assert_eq!(kinds(&events), [ContactKind::Stopped], "{events:?}");
    assert_eq!((events[0].a, events[0].b), (floor, falling));
    assert!(!events[0].removed);
    assert_eq!(events[0].contact, None);
}

#[test]
fn a_sensor_reports_enter_and_exit_without_a_point() {
    let mut app = app();
    app.world_mut()
        .resource_mut::<crate::PhysicsSettings>()
        .gravity = [0.0; 3];
    let zone = app
        .world_mut()
        .spawn((
            PhysicsCollider::cuboid(1.0, 1.0, 1.0)
                .unwrap()
                .with_sensor(true)
                .with_report_events(true),
            Transform::from_xyz(0.0, 0.0, 0.0),
        ))
        .id();
    let mover = app
        .world_mut()
        .spawn((
            PhysicsBody::dynamic(),
            PhysicsCollider::cuboid(0.25, 0.25, 0.25).unwrap(),
            PhysicsVelocity::new([3.0, 0.0, 0.0], [0.0; 3]).unwrap(),
            Transform::from_xyz(-3.0, 0.0, 0.0),
        ))
        .id();

    let events = run(&mut app, 180);
    assert_eq!(
        kinds(&events),
        [ContactKind::Started, ContactKind::Stopped],
        "{events:?}"
    );
    for event in &events {
        assert_eq!((event.a, event.b), (zone, mover));
        assert!(event.sensor);
        assert!(event.a_reports && !event.b_reports);
        assert_eq!(event.contact, None);
        assert!(!event.removed);
    }
}

#[test]
fn despawning_mid_contact_gives_a_removed_stop() {
    let mut app = app();
    let floor = ground(app.world_mut(), false);
    let resting = cube(app.world_mut(), [0.0, 1.0, 0.0], true);
    assert_eq!(kinds(&run(&mut app, 60)), [ContactKind::Started]);

    app.world_mut().despawn(resting);
    let events = run(&mut app, 2);
    assert_eq!(kinds(&events), [ContactKind::Stopped], "{events:?}");
    let stop = events[0];
    assert_eq!((stop.a, stop.b), (floor, resting));
    assert!(stop.removed && !stop.sensor);
    // the removed collider's flag survives it
    assert!(stop.b_reports && !stop.a_reports);
    assert!(app.world().get_entity(resting).is_err());
}

#[test]
fn removing_the_floor_collider_stops_its_contacts() {
    let mut app = app();
    let floor = ground(app.world_mut(), true);
    let resting = cube(app.world_mut(), [0.0, 1.0, 0.0], false);
    assert_eq!(kinds(&run(&mut app, 60)), [ContactKind::Started]);

    app.world_mut()
        .entity_mut(floor)
        .remove::<PhysicsCollider>();
    let events = run(&mut app, 1);
    assert_eq!(kinds(&events), [ContactKind::Stopped], "{events:?}");
    assert_eq!((events[0].a, events[0].b), (floor, resting));
    assert!(events[0].removed && events[0].a_reports);
    assert!(app.world().get_entity(floor).is_ok());
}

#[test]
fn without_the_flag_nothing_is_reported() {
    let mut app = app();
    ground(app.world_mut(), false);
    let falling = cube(app.world_mut(), [0.0, 3.0, 0.0], false);
    assert_eq!(run(&mut app, 120), [] as [crate::contacts::ContactEvent; 0]);
    app.world_mut().despawn(falling);
    assert_eq!(run(&mut app, 2), [] as [crate::contacts::ContactEvent; 0]);
    assert_eq!(physics(&app).contact_events_dropped(), 0);
}

#[test]
fn turning_the_flag_on_takes_effect_at_the_next_tick() {
    let mut app = app();
    ground(app.world_mut(), false);
    let falling = cube(app.world_mut(), [0.0, 3.0, 0.0], false);
    assert_eq!(run(&mut app, 5), [] as [crate::contacts::ContactEvent; 0]);

    let collider = PhysicsCollider::cuboid(0.5, 0.5, 0.5)
        .unwrap()
        .with_report_events(true);
    app.world_mut().entity_mut(falling).insert(collider);
    assert_eq!(kinds(&run(&mut app, 120)), [ContactKind::Started]);

    // and off again: the stop isn't reported
    app.world_mut()
        .entity_mut(falling)
        .insert(collider.with_report_events(false));
    app.world_mut()
        .entity_mut(falling)
        .insert(PhysicsExternalImpulse::new([0.0, 20.0, 0.0], [0.0; 3]).unwrap());
    assert_eq!(run(&mut app, 10), [] as [crate::contacts::ContactEvent; 0]);
}

#[test]
fn a_ticks_events_are_in_spawn_order_and_replaced_by_the_next() {
    let mut app = app();
    let floor = ground(app.world_mut(), false);
    let cubes: Vec<Entity> = (0..4)
        .map(|i| cube(app.world_mut(), [i as f32 * 2.0 - 3.0, 3.0, 0.0], true))
        .collect();

    // all four land in the same tick
    let mut landed = Vec::new();
    for _ in 0..120 {
        app.world_mut().run_schedule(FixedUpdate);
        let events = physics(&app).contact_events();
        if !events.is_empty() {
            landed = events.to_vec();
            break;
        }
    }
    assert_eq!(landed.len(), 4, "{landed:?}");
    assert_eq!(landed.iter().map(|e| e.a).collect::<Vec<_>>(), [floor; 4]);
    assert_eq!(landed.iter().map(|e| e.b).collect::<Vec<_>>(), cubes);

    let steps = physics(&app).steps();
    app.world_mut().run_schedule(FixedUpdate);
    assert_eq!(physics(&app).steps(), steps + 1);
    assert_eq!(physics(&app).contact_events(), []);
}

/// rapier collider handles for `n` entities, as the collector sees them
fn colliders_for(world: &mut World, n: usize) -> (ColliderSet, Vec<(ColliderHandle, Entity)>) {
    let mut set = ColliderSet::new();
    let handles = (0..n)
        .map(|_| {
            let entity = world.spawn_empty().id();
            let collider = rapier3d::prelude::ColliderBuilder::ball(0.5)
                .user_data(crate::world::user_data(entity))
                .active_events(rapier3d::prelude::ActiveEvents::COLLISION_EVENTS)
                .build();
            (set.insert(collider), entity)
        })
        .collect();
    (set, handles)
}

#[test]
fn the_collector_sorts_stops_first_then_by_spawn_order() {
    let mut world = World::new();
    let (set, handles) = colliders_for(&mut world, 4);
    let bodies = RigidBodySet::new();
    let removed = HashMap::new();
    let collector = Collector::new(&removed);
    let [h0, h1, h2, h3] = [handles[0].0, handles[1].0, handles[2].0, handles[3].0];
    let none = CollisionEventFlags::empty();
    // rapier's order, with the pairs given backwards
    for event in [
        CollisionEvent::Started(h3, h2, none),
        CollisionEvent::Started(h1, h0, none),
        CollisionEvent::Stopped(h2, h1, none),
        CollisionEvent::Started(h2, h0, CollisionEventFlags::SENSOR),
        CollisionEvent::Stopped(h3, h0, none),
    ] {
        collector.handle_collision_event(&bodies, &set, event, None);
    }
    let (events, dropped) = collector.finish();
    assert_eq!(dropped, 0);
    let e = |i: usize| handles[i].1;
    let got: Vec<_> = events.iter().map(|ev| (ev.kind, ev.a, ev.b)).collect();
    assert_eq!(
        got,
        [
            (ContactKind::Stopped, e(0), e(3)),
            (ContactKind::Stopped, e(1), e(2)),
            (ContactKind::Started, e(0), e(1)),
            (ContactKind::Started, e(0), e(2)),
            (ContactKind::Started, e(2), e(3)),
        ]
    );
    assert!(events[3].sensor);
}

#[test]
fn the_collector_caps_a_tick_and_counts_what_it_drops() {
    let mut world = World::new();
    let (set, handles) = colliders_for(&mut world, 2);
    let bodies = RigidBodySet::new();
    let gone = world.spawn_empty().id();
    // a removed collider's handle, no longer in the set
    let gone_handle = ColliderHandle::from_raw_parts(999, 0);
    let removed = HashMap::from([(
        gone_handle,
        RemovedCollider {
            entity: gone,
            reports: false,
        },
    )]);
    let collector = Collector::new(&removed);
    let (h0, h1) = (handles[0].0, handles[1].0);
    let extra = 5;
    for _ in 0..MAX_CONTACT_EVENTS_PER_TICK + extra {
        collector.handle_collision_event(
            &bodies,
            &set,
            CollisionEvent::Started(h0, h1, CollisionEventFlags::empty()),
            None,
        );
    }
    collector.handle_collision_event(
        &bodies,
        &set,
        CollisionEvent::Stopped(h1, gone_handle, CollisionEventFlags::REMOVED),
        None,
    );
    // a handle that names nothing is dropped, not counted
    collector.handle_collision_event(
        &bodies,
        &set,
        CollisionEvent::Stopped(
            h0,
            ColliderHandle::from_raw_parts(7, 3),
            CollisionEventFlags::empty(),
        ),
        None,
    );
    let (events, dropped) = collector.finish();
    assert_eq!(events.len(), MAX_CONTACT_EVENTS_PER_TICK as usize);
    // the stop is kept, the last starts went
    assert_eq!(dropped, extra + 1);
    assert_eq!(events[0].kind, ContactKind::Stopped);
    assert!(events[0].removed);
    assert_eq!((events[0].a, events[0].b), (handles[1].1, gone));
    assert!(events[0].a_reports && !events[0].b_reports);
}
