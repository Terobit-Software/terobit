//! contact notices: landing, resting, pushing off, sensors, other modules'
//! entities (the same handle a query gives), the module's own pairs, host
//! entities, the opt-in flag, the foreign cap, despawns mid-contact, and
//! the queue's batches and cap

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]

use bevy::transform::components::Transform;
use runtime_consts::sandbox::{MAX_MODULE_CONTACT_NOTICES, MAX_MODULE_HANDLES};
use runtime_physics::{PhysicsBody, PhysicsCollider, PhysicsSettings};
use terobit_v1_abi::{
    ecs::{
        components::{
            body::{self, BODY_KIND_DYNAMIC, BODY_KIND_FIXED, RIGID_BODY_COMPONENT_ID},
            collider::{self, COLLIDER_COMPONENT_ID, COLLIDER_SHAPE_CUBOID},
            force::{self, EXTERNAL_IMPULSE_COMPONENT_ID},
            velocity::{self, VELOCITY_COMPONENT_ID},
        },
        physics::{HIT_FOREIGN, QUERY_HIT_LEN, QUERY_REQUEST_LEN, QueryHit, QueryRequest},
    },
    handles::NULL_HANDLE,
    notices::{
        CONTACT_HAS_POINT, CONTACT_NOTICE_CAPACITY, CONTACT_OTHER_FOREIGN, CONTACT_OTHER_REFUSED,
        CONTACT_REMOVED, CONTACT_SENSOR, CONTACT_STARTED, CONTACT_STOPPED, ContactEvent,
        ContactNotices,
    },
};

use super::*;
use crate::{
    bench_support::spawn_owned,
    contacts::{ContactQueue, route_tick},
    owned::{ModuleOwned, drain_despawns},
    physics_query::{self, Caller, QueryKind},
};

fn abi_body(kind: u32) -> body::RigidBody {
    body::RigidBody {
        kind,
        gravity_scale: 1.0,
        linear_damping: 0.0,
        angular_damping: 0.0,
        locked_axes: 0,
        ccd: 0,
        can_sleep: 1,
    }
}

fn abi_cube(half: [f32; 3], sensor: bool, report: bool) -> collider::Collider {
    collider::Collider {
        shape: COLLIDER_SHAPE_CUBOID,
        size: half,
        density: 1.0,
        friction: 0.5,
        restitution: 0.0,
        sensor: u32::from(sensor),
        memberships: u32::MAX,
        filter: u32::MAX,
        report_events: u32::from(report),
    }
}

/// a body of `kind` with a cube collider of `half` extents at `at`, as
/// component records
fn records(kind: u32, at: [f32; 3], collider: collider::Collider) -> Vec<u8> {
    let mut c = transform_component_at(at);
    c.extend(component(RIGID_BODY_COMPONENT_ID, abi_body(kind)));
    c.extend(component(COLLIDER_COMPONENT_ID, collider));
    c
}

/// the module's dynamic 1 m cube at `at`, spawned by command
fn module_cube(h: &mut Harness, at: [f32; 3], report: bool) -> (Handle, Entity) {
    h.spawn(&records(
        BODY_KIND_DYNAMIC,
        at,
        abi_cube([0.5; 3], false, report),
    ))
}

/// a 100 m slab no module owns, its top at y = 0
fn host_ground(h: &mut Harness) -> Entity {
    h.world
        .spawn((
            PhysicsCollider::cuboid(50.0, 0.5, 50.0).unwrap(),
            Transform::from_xyz(0.0, -0.5, 0.0),
        ))
        .id()
}

/// every queued event of `state`, through the batches a stage would write
fn take_all(state: &mut HostState) -> Vec<ContactEvent> {
    let mut out = Vec::new();
    loop {
        let batch = state.contacts.take_batch();
        out.extend_from_slice(&batch.events[..batch.count as usize]);
        if batch.overflow == 0 {
            return out;
        }
    }
}

/// runs `n` ticks, routing each to `h`'s module and `others` like the
/// post-physics stage does; every module's events in order
fn run_with(h: &mut Harness, others: &mut [&mut HostState], n: u32) -> Vec<Vec<ContactEvent>> {
    let mut out = vec![Vec::new(); others.len() + 1];
    for _ in 0..n {
        h.tick(1);
        let mut modules: Vec<&mut HostState> = vec![&mut h.state];
        modules.extend(others.iter_mut().map(|s| &mut **s));
        route_tick(&mut h.world, &mut modules);
        for (events, state) in out.iter_mut().zip(modules) {
            events.extend(take_all(state));
        }
    }
    out
}

fn run(h: &mut Harness, n: u32) -> Vec<ContactEvent> {
    run_with(h, &mut [], n).swap_remove(0)
}

fn kinds(events: &[ContactEvent]) -> Vec<u32> {
    events.iter().map(|e| e.kind).collect()
}

fn close(a: [f32; 3], b: [f32; 3], tolerance: f32) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < tolerance)
}

fn impulse_up(h: &mut Harness, handle: Handle) {
    let status = h.apply(&[insert_record(
        handle,
        &component(
            EXTERNAL_IMPULSE_COMPONENT_ID,
            force::ExternalImpulse {
                linear: [0.0, 20.0, 0.0],
                angular: [0.0; 3],
            },
        ),
    )]);
    assert_eq!(status, CommandStatus::OK);
}

#[test]
fn a_falling_cube_starts_once_on_host_ground_then_rests_quietly() {
    let mut h = Harness::with_physics();
    host_ground(&mut h);
    let (cube, _) = module_cube(&mut h, [0.0, 2.0, 0.0], true);

    let events = run(&mut h, 90);
    assert_eq!(kinds(&events), [CONTACT_STARTED], "{events:?}");
    let landed = events[0];
    assert_eq!(landed.this, cube);
    // no module owns the ground
    assert_eq!(landed.other, NULL_HANDLE);
    assert_eq!(landed.flags, CONTACT_HAS_POINT);
    // from the ground up into the cube, on the ground's top
    assert!(close(landed.normal, [0.0, 1.0, 0.0], 0.01), "{landed:?}");
    assert!(landed.point[1].abs() < 0.1, "{landed:?}");

    assert_eq!(
        run(&mut h, 240),
        [] as [terobit_v1_abi::notices::ContactEvent; 0]
    );
}

#[test]
fn pushing_a_resting_cube_off_gives_a_stop() {
    let mut h = Harness::with_physics();
    host_ground(&mut h);
    let (cube, _) = module_cube(&mut h, [0.0, 0.6, 0.0], true);
    assert_eq!(kinds(&run(&mut h, 60)), [CONTACT_STARTED]);

    impulse_up(&mut h, cube);
    let events = run(&mut h, 10);
    assert_eq!(kinds(&events), [CONTACT_STOPPED], "{events:?}");
    assert_eq!((events[0].this, events[0].other), (cube, NULL_HANDLE));
    // a stop has no point
    assert_eq!(events[0].flags, 0);
    assert_eq!((events[0].point, events[0].normal), ([0.0; 3], [0.0; 3]));
}

#[test]
fn a_sensor_zone_reports_enter_and_exit() {
    let mut h = Harness::with_physics();
    h.world.resource_mut::<PhysicsSettings>().gravity = [0.0; 3];
    let (zone, _) = h.spawn(&records(
        BODY_KIND_FIXED,
        [0.0, 0.0, 0.0],
        abi_cube([1.0; 3], true, true),
    ));
    let mut c = records(
        BODY_KIND_DYNAMIC,
        [-3.0, 0.0, 0.0],
        abi_cube([0.25; 3], false, false),
    );
    c.extend(component(
        VELOCITY_COMPONENT_ID,
        velocity::Velocity {
            linear: [3.0, 0.0, 0.0],
            angular: [0.0; 3],
        },
    ));
    let (mover, _) = h.spawn(&c);

    let events = run(&mut h, 180);
    assert_eq!(
        kinds(&events),
        [CONTACT_STARTED, CONTACT_STOPPED],
        "{events:?}"
    );
    for event in &events {
        // the zone reports; the mover is its own, so its handle
        assert_eq!((event.this, event.other), (zone, mover));
        assert_eq!(event.flags, CONTACT_SENSOR);
    }
}

/// a fixed 1 m block of another module at `(x, 0, 0)`, without events
fn foreign_block(h: &mut Harness, other: &mut HostState, x: f32) -> Entity {
    spawn_owned(&mut h.world, other, 1, |_| {
        (
            PhysicsCollider::cuboid(0.5, 0.5, 0.5).unwrap(),
            Transform::from_xyz(x, 0.0, 0.0),
        )
    })[0]
}

/// the first hit of a ray from `from` along `direction`, for `h`'s module
fn raycast(h: &mut Harness, from: [f32; 3], direction: [f32; 3]) -> QueryHit {
    let mut memory = vec![0u8; 8192];
    let request = QueryRequest {
        position: from,
        rotation: [0.0, 0.0, 0.0, 1.0],
        direction,
        max_distance: 100.0,
        shape: 0,
        size: [0.0; 3],
        memberships: u32::MAX,
        filter: u32::MAX,
        flags: 0,
        exclude: Handle::default(),
    };
    memory[1024..1024 + QUERY_REQUEST_LEN].copy_from_slice(bytemuck::bytes_of(&request));
    let HostState {
        id,
        handles,
        physics_queries,
        physics_query_budget,
        ..
    } = &mut h.state;
    let n = physics_query::run(
        QueryKind::Raycast,
        &mut h.world,
        Caller {
            module: *id,
            table: handles,
            queries: physics_queries,
            budget: physics_query_budget,
        },
        &mut memory,
        1024,
        4096,
        QUERY_HIT_LEN as i32,
    )
    .unwrap_or_else(|e| panic!("raycast failed: {e}"));
    assert_eq!(n, 1);
    bytemuck::pod_read_unaligned(&memory[4096..4096 + QUERY_HIT_LEN])
}

#[test]
fn another_modules_entity_is_the_read_only_handle_a_query_gives() {
    let mut h = Harness::with_physics();
    let mut neighbor = HostState::new();
    let block = foreign_block(&mut h, &mut neighbor, 0.0);
    let (cube, _) = module_cube(&mut h, [0.0, 2.0, 0.0], true);

    let events = run_with(&mut h, &mut [&mut neighbor], 90);
    let (ours, theirs) = (&events[0], &events[1]);
    assert_eq!(kinds(ours), [CONTACT_STARTED], "{ours:?}");
    assert_eq!(ours[0].this, cube);
    assert_eq!(ours[0].flags, CONTACT_OTHER_FOREIGN | CONTACT_HAS_POINT);
    assert_eq!(h.state.handles.entity_of(ours[0].other), Some(block));
    // the block doesn't report, so its module hears nothing
    assert_eq!(theirs.as_slice(), []);
    assert_eq!(neighbor.handles.foreign_count(), 0);

    // a ray from the side hits the block: the same read-only handle
    let hit = raycast(&mut h, [-5.0, 0.0, 0.0], [1.0, 0.0, 0.0]);
    assert_eq!(hit.handle, ours[0].other);
    assert_eq!(hit.flags, HIT_FOREIGN);
    assert_eq!(h.state.handles.foreign_count(), 1);
}

#[test]
fn past_the_foreign_cap_other_is_null_and_refused() {
    let mut h = Harness::with_physics();
    // a module that may hold no read-only handles, landing on h's block
    let mut capped = HostState::new();
    capped.handles = HandleTable::with_caps(MAX_MODULE_HANDLES, 0);
    let mut owner = HostState::new();
    foreign_block(&mut h, &mut owner, 0.0);
    let cube = spawn_owned(&mut h.world, &mut capped, 1, |_| {
        (
            PhysicsBody::dynamic(),
            PhysicsCollider::cuboid(0.5, 0.5, 0.5)
                .unwrap()
                .with_report_events(true),
            Transform::from_xyz(0.0, 2.0, 0.0),
        )
    })[0];
    let cube_handle = h.world.get::<ModuleOwned>(cube).unwrap().handle;

    let events = run_with(&mut h, &mut [&mut capped], 90).swap_remove(1);
    assert_eq!(kinds(&events), [CONTACT_STARTED], "{events:?}");
    assert_eq!(events[0].this, cube_handle);
    assert_eq!(events[0].other, NULL_HANDLE);
    assert_eq!(
        events[0].flags,
        CONTACT_OTHER_FOREIGN | CONTACT_OTHER_REFUSED | CONTACT_HAS_POINT
    );
    assert_eq!(capped.handles.foreign_count(), 0);
}

#[test]
fn two_of_the_modules_own_entities_give_one_event() {
    let mut h = Harness::with_physics();
    // both report: one event, the one spawned first is `this`
    let (floor, _) = h.spawn(&records(
        BODY_KIND_FIXED,
        [0.0, -0.5, 0.0],
        abi_cube([50.0, 0.5, 50.0], false, true),
    ));
    let (cube, _) = module_cube(&mut h, [0.0, 2.0, 0.0], true);
    let events = run(&mut h, 90);
    assert_eq!(kinds(&events), [CONTACT_STARTED], "{events:?}");
    assert_eq!((events[0].this, events[0].other), (floor, cube));
    assert_eq!(events[0].flags, CONTACT_HAS_POINT);
    // from the cube toward the floor: other's surface normal
    assert!(
        close(events[0].normal, [0.0, -1.0, 0.0], 0.01),
        "{events:?}"
    );

    // only the cube reports: it is `this`
    let mut h = Harness::with_physics();
    let (floor, _) = h.spawn(&records(
        BODY_KIND_FIXED,
        [0.0, -0.5, 0.0],
        abi_cube([50.0, 0.5, 50.0], false, false),
    ));
    let (cube, _) = module_cube(&mut h, [0.0, 2.0, 0.0], true);
    let events = run(&mut h, 90);
    assert_eq!(kinds(&events), [CONTACT_STARTED], "{events:?}");
    assert_eq!((events[0].this, events[0].other), (cube, floor));
    assert!(close(events[0].normal, [0.0, 1.0, 0.0], 0.01), "{events:?}");
    // no read-only handle for its own entity
    assert_eq!(h.state.handles.foreign_count(), 0);
}

#[test]
fn without_report_events_nothing_arrives() {
    let mut h = Harness::with_physics();
    let mut neighbor = HostState::new();
    foreign_block(&mut h, &mut neighbor, 0.0);
    let (cube, _) = module_cube(&mut h, [0.0, 2.0, 0.0], false);
    let events = run_with(&mut h, &mut [&mut neighbor], 90);
    assert!(events.iter().all(Vec::is_empty), "{events:?}");
    // nothing was handed out either
    assert_eq!(h.state.handles.foreign_count(), 0);

    // turned on by INSERT: the next landing reports
    let status = h.apply(&[insert_record(
        cube,
        &component(COLLIDER_COMPONENT_ID, abi_cube([0.5; 3], false, true)),
    )]);
    assert_eq!(status, CommandStatus::OK);
    impulse_up(&mut h, cube);
    let events = run(&mut h, 360);
    // rapier reports leaving though the start was before the flag; then
    // the landing
    assert_eq!(
        kinds(&events),
        [CONTACT_STOPPED, CONTACT_STARTED],
        "{events:?}"
    );
}

#[test]
fn the_modules_own_despawn_mid_contact_gives_a_removed_stop_with_a_stale_handle() {
    let mut h = Harness::with_physics();
    host_ground(&mut h);
    let (cube, _) = module_cube(&mut h, [0.0, 0.6, 0.0], true);
    assert_eq!(kinds(&run(&mut h, 60)), [CONTACT_STARTED]);

    assert_eq!(h.apply(&[despawn_record(cube)]), CommandStatus::OK);
    let events = run(&mut h, 2);
    assert_eq!(kinds(&events), [CONTACT_STOPPED], "{events:?}");
    assert_eq!((events[0].this, events[0].other), (cube, NULL_HANDLE));
    assert_eq!(events[0].flags, CONTACT_REMOVED);
    // already stale
    assert_eq!(h.table().state(cube), None);
}

#[test]
fn a_host_despawn_mid_contact_gives_a_removed_stop_and_a_notice() {
    let mut h = Harness::with_physics();
    let mut neighbor = HostState::new();
    let block = foreign_block(&mut h, &mut neighbor, 0.0);
    let (cube, _) = module_cube(&mut h, [0.0, 1.2, 0.0], true);
    let started = run_with(&mut h, &mut [&mut neighbor], 60).swap_remove(0);
    assert_eq!(kinds(&started), [CONTACT_STARTED]);
    let held = started[0].other;

    // the neighbor's block goes: the stop names the handle the module held
    h.world.despawn(block);
    let events = run(&mut h, 2);
    assert_eq!(kinds(&events), [CONTACT_STOPPED], "{events:?}");
    assert_eq!((events[0].this, events[0].other), (cube, held));
    assert_eq!(events[0].flags, CONTACT_REMOVED | CONTACT_OTHER_FOREIGN);
    // which its despawn notice frees before the next stage
    let HostState {
        id,
        handles,
        notices,
        ..
    } = &mut h.state;
    drain_despawns(&mut h.world, *id, handles, notices);
    assert_eq!(h.queued_notices(), vec![held]);
    assert_eq!(h.table().state(held), None);
}

#[test]
fn a_host_despawn_of_the_modules_cube_mid_contact_gives_a_removed_stop() {
    let mut h = Harness::with_physics();
    host_ground(&mut h);
    let (cube, cube_entity) = module_cube(&mut h, [0.0, 0.6, 0.0], true);
    assert_eq!(kinds(&run(&mut h, 60)), [CONTACT_STARTED]);

    h.world.despawn(cube_entity);
    let events = run(&mut h, 2);
    assert_eq!(kinds(&events), [CONTACT_STOPPED], "{events:?}");
    assert_eq!((events[0].this, events[0].other), (cube, NULL_HANDLE));
    assert_eq!(events[0].flags, CONTACT_REMOVED);
}

#[test]
fn a_despawned_foreign_entity_the_module_never_held_is_null() {
    let mut h = Harness::with_physics();
    let mut neighbor = HostState::new();
    let block = foreign_block(&mut h, &mut neighbor, 0.0);
    let (cube, _) = module_cube(&mut h, [0.0, 1.2, 0.0], true);
    // no routing while it lands, so the module never got a handle
    h.tick(60);
    let mut modules: Vec<&mut HostState> = vec![&mut neighbor];
    route_tick(&mut h.world, &mut modules);
    assert_eq!(h.state.handles.foreign_count(), 0);

    h.world.despawn(block);
    let events = run(&mut h, 2);
    assert_eq!(kinds(&events), [CONTACT_STOPPED], "{events:?}");
    assert_eq!((events[0].this, events[0].other), (cube, NULL_HANDLE));
    assert_eq!(events[0].flags, CONTACT_REMOVED | CONTACT_OTHER_FOREIGN);
}

#[test]
fn a_tick_is_routed_once_and_a_missing_module_gets_nothing() {
    let mut h = Harness::with_physics();
    let mut neighbor = HostState::new();
    foreign_block(&mut h, &mut neighbor, 0.0);
    let (_, cube) = module_cube(&mut h, [0.0, 1.2, 0.0], true);
    for _ in 0..60 {
        h.tick(1);
        // the module isn't routed to (poisoned, or no export): no handles
        route_tick(&mut h.world, &mut [&mut neighbor]);
    }
    assert_eq!(h.state.handles.foreign_count(), 0);
    assert!(h.state.contacts.is_empty());

    // knocked off and landing again, routed twice per tick: once each
    h.world
        .entity_mut(cube)
        .insert(runtime_physics::PhysicsExternalImpulse::new([0.0, 10.0, 0.0], [0.0; 3]).unwrap());
    let mut events = Vec::new();
    for _ in 0..240 {
        h.tick(1);
        route_tick(&mut h.world, &mut [&mut h.state]);
        route_tick(&mut h.world, &mut [&mut h.state]);
        events.extend(take_all(&mut h.state));
    }
    assert_eq!(kinds(&events), [CONTACT_STOPPED, CONTACT_STARTED]);
}

fn event(slot: u32) -> ContactEvent {
    ContactEvent {
        kind: CONTACT_STARTED,
        flags: 0,
        this: Handle {
            slot,
            generation: 0,
        },
        other: NULL_HANDLE,
        point: [0.0; 3],
        normal: [0.0; 3],
    }
}

#[test]
fn overflow_carries_to_the_next_stage() {
    let mut queue = ContactQueue::default();
    let total = CONTACT_NOTICE_CAPACITY as u32 + 5;
    for slot in 0..total {
        queue.push(event(slot));
    }
    let first = queue.take_batch();
    assert_eq!(first.count as usize, CONTACT_NOTICE_CAPACITY);
    assert_eq!((first.overflow, first.dropped), (1, 0));
    assert_eq!(first.events[0].this.slot, 0);
    let second = queue.take_batch();
    assert_eq!((second.count, second.overflow, second.dropped), (5, 0, 0));
    assert_eq!(second.events[4].this.slot, total - 1);
    assert_eq!(queue.take_batch(), ContactNotices::EMPTY);
}

#[test]
fn the_queue_cap_counts_drops_and_a_failed_write_keeps_everything() {
    let mut queue = ContactQueue::default();
    let extra = 7;
    for slot in 0..MAX_MODULE_CONTACT_NOTICES + extra {
        queue.push(event(slot));
    }
    // the newest were dropped, not the oldest
    assert_eq!(queue.len(), MAX_MODULE_CONTACT_NOTICES as usize);
    assert_eq!(queue.dropped(), extra);
    assert_eq!(queue.iter().next().map(|e| e.this.slot), Some(0));

    let batch = queue.take_batch();
    assert_eq!(batch.dropped, extra);
    assert_eq!(queue.dropped(), 0);
    // a batch that couldn't be written goes back, drops included
    queue.restore(&batch);
    assert_eq!(queue.len(), MAX_MODULE_CONTACT_NOTICES as usize);
    assert_eq!(queue.dropped(), extra);
    let again = queue.take_batch();
    assert_eq!(again, batch);

    // drained a batch at a time it empties, and the count reported once
    let mut seen = again.count;
    loop {
        let batch = queue.take_batch();
        assert_eq!(batch.dropped, 0);
        seen += batch.count;
        if batch.overflow == 0 {
            break;
        }
    }
    assert_eq!(seen, MAX_MODULE_CONTACT_NOTICES);
}
