//! physics queries and read-only handles: own and foreign hits, the same
//! handle every time, reading through one, every write through one
//! rejected, despawn notices, release, the caps, bad requests, and what a
//! query sees before and after a tick

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]
#![allow(
    clippy::too_many_lines,
    reason = "a table-driven test reads best as one function"
)]

use bevy::transform::components::Transform;
use runtime_consts::{
    physics::{MAX_PHYSICS_QUERIES_PER_STAGE, MAX_QUERY_HITS},
    sandbox::MAX_MODULE_HANDLES,
};
use runtime_physics::{PhysicsBody, PhysicsCollider, PhysicsSettings};
use terobit_v1_abi::{
    commands::STATUS_READ_ONLY_HANDLE,
    ecs::{
        components::{
            collider::{COLLIDER_SHAPE_CUBOID, COLLIDER_SHAPE_SPHERE},
            mesh::{self, MESH_COMPONENT_ID},
            velocity::VELOCITY_COMPONENT_ID,
        },
        direct::{ACCESS_READ, ACCESS_WITH},
        physics::{
            QueryHit, QueryRequest, HIT_FOREIGN, HIT_HANDLE_REFUSED, QUERY_BAD_REQUEST,
            QUERY_BUFFER_TOO_SMALL, QUERY_FLAG_ALL, QUERY_FLAG_EXCLUDE, QUERY_FLAG_HOLLOW,
            QUERY_FLAG_SENSORS, QUERY_HIT_LEN, QUERY_LIMIT_REACHED, QUERY_OUT_OF_BOUNDS,
            QUERY_REQUEST_LEN, QUERY_UNAVAILABLE,
        },
    },
    handles::{
        HANDLE_BAD_LENGTH, HANDLE_NOT_FOREIGN, HANDLE_OUT_OF_BOUNDS, HANDLE_STALE,
        HANDLE_UNKNOWN_COMPONENT, NULL_HANDLE,
    },
};

use super::{
    direct::{bind, register as register_direct},
    *,
};
use crate::{
    bench_support::spawn_owned,
    handles::HandleTable,
    owned::{drain_despawns, ForeignHeld, ModuleOwned},
    physics_query::{self, Caller, QueryKind},
};

const MEMORY_LEN: usize = 64 * 1024;
const REQUEST_AT: i32 = 1024;
const HITS_AT: i32 = 4096;
const DOWN: [f32; 3] = [0.0, -1.0, 0.0];

fn ray(origin: [f32; 3], direction: [f32; 3], max: f32) -> QueryRequest {
    QueryRequest {
        position: origin,
        rotation: [0.0, 0.0, 0.0, 1.0],
        direction,
        max_distance: max,
        shape: 0,
        size: [0.0; 3],
        memberships: u32::MAX,
        filter: u32::MAX,
        flags: 0,
        exclude: Handle::default(),
    }
}

fn down_from(x: f32) -> QueryRequest {
    ray([x, 10.0, 0.0], DOWN, 100.0)
}

/// a shape query for a box of `half` half extents at `at`
fn boxed(at: [f32; 3], half: f32) -> QueryRequest {
    QueryRequest {
        shape: COLLIDER_SHAPE_CUBOID,
        size: [half; 3],
        ..ray(at, DOWN, 100.0)
    }
}

/// runs one query with room for `capacity` hits; the hits or the code
fn query(
    h: &mut Harness,
    kind: QueryKind,
    request: QueryRequest,
    capacity: usize,
) -> Result<Vec<QueryHit>, i32> {
    let mut memory = vec![0u8; MEMORY_LEN];
    let at = REQUEST_AT as usize;
    memory[at..at + QUERY_REQUEST_LEN].copy_from_slice(bytemuck::bytes_of(&request));
    let len = (capacity * QUERY_HIT_LEN) as i32;
    raw_query(h, kind, &mut memory, REQUEST_AT, HITS_AT, len).map(|n| {
        let at = HITS_AT as usize;
        bytemuck::pod_collect_to_vec(&memory[at..at + n as usize * QUERY_HIT_LEN])
    })
}

fn raw_query(
    h: &mut Harness,
    kind: QueryKind,
    memory: &mut [u8],
    request_ptr: i32,
    hits_ptr: i32,
    hits_len: i32,
) -> Result<i32, i32> {
    let HostState {
        id,
        handles,
        physics_queries,
        physics_query_budget,
        ..
    } = &mut h.state;
    physics_query::run(
        kind,
        &mut h.world,
        Caller {
            module: *id,
            table: handles,
            queries: physics_queries,
            budget: physics_query_budget,
        },
        memory,
        request_ptr,
        hits_ptr,
        hits_len,
    )
    .map_err(|e| e.code())
}

fn first(h: &mut Harness, request: QueryRequest) -> Option<QueryHit> {
    match query(h, QueryKind::Raycast, request, 1) {
        Ok(hits) => hits.first().copied(),
        Err(code) => panic!("raycast failed with {code}"),
    }
}

fn get<T: bytemuck::Pod>(h: &Harness, handle: Handle, id: u32) -> Result<Option<T>, i32> {
    let mut memory = vec![0u8; MEMORY_LEN];
    let len = size_of::<T>();
    match physics_query::get(
        &h.world,
        &h.state.handles,
        &mut memory,
        handle,
        id as i32,
        64,
        len as i32,
    ) {
        Ok(0) => Ok(None),
        Ok(_) => Ok(Some(bytemuck::pod_read_unaligned(&memory[64..64 + len]))),
        Err(e) => Err(e.code()),
    }
}

fn release(h: &mut Harness, handle: Handle) -> Result<i32, i32> {
    physics_query::release(&mut h.world, h.state.id, &mut h.state.handles, handle)
        .map_err(|e| e.code())
}

/// drains the despawn log into the module's table and notices, as a stage
/// does
fn drain(h: &mut Harness) {
    let HostState {
        id,
        handles,
        notices,
        ..
    } = &mut h.state;
    drain_despawns(&mut h.world, *id, handles, notices);
}

/// a fixed 1 m cube collider at `(x, 0, 0)` with a mesh, bound to `state`'s
/// module without commands
fn owned_block(h: &mut Harness, state: &mut HostState, x: f32) -> Entity {
    spawn_owned(&mut h.world, state, 1, |_| {
        (
            PhysicsCollider::cuboid(0.5, 0.5, 0.5).unwrap(),
            Transform::from_xyz(x, 0.0, 0.0),
            crate::render::ModuleMesh(crate::render::MeshShape::Sphere { radius: 2.0 }),
        )
    })[0]
}

/// a dynamic body with a 1 m cube collider, as component records
fn body_and_cube() -> Vec<u8> {
    use terobit_v1_abi::ecs::components::{body, collider};
    let mut c = component(
        body::RIGID_BODY_COMPONENT_ID,
        body::RigidBody {
            kind: body::BODY_KIND_DYNAMIC,
            gravity_scale: 1.0,
            linear_damping: 0.0,
            angular_damping: 0.0,
            locked_axes: 0,
            ccd: 0,
            can_sleep: 1,
        },
    );
    c.extend(component(
        collider::COLLIDER_COMPONENT_ID,
        collider::Collider {
            shape: COLLIDER_SHAPE_CUBOID,
            size: [0.5; 3],
            density: 1.0,
            friction: 0.5,
            restitution: 0.0,
            sensor: 0,
            memberships: u32::MAX,
            filter: u32::MAX,
            report_events: 0,
        },
    ));
    c
}

fn host_block(h: &mut Harness, x: f32) -> Entity {
    h.world
        .spawn((
            PhysicsCollider::cuboid(0.5, 0.5, 0.5).unwrap(),
            Transform::from_xyz(x, 0.0, 0.0),
        ))
        .id()
}

/// physics, this module's block at x = 0, another module's at 3 and the
/// host's at 6, stepped once so queries see them
struct World3 {
    h: Harness,
    own: Entity,
    other: Entity,
    host: Entity,
    other_module: HostState,
}

fn world3() -> World3 {
    let mut h = Harness::with_physics();
    let mut me = std::mem::replace(&mut h.state, HostState::new());
    let own = owned_block(&mut h, &mut me, 0.0);
    h.state = me;
    let mut other_module = HostState::new();
    let other = owned_block(&mut h, &mut other_module, 3.0);
    let host = host_block(&mut h, 6.0);
    h.tick(1);
    World3 {
        h,
        own,
        other,
        host,
        other_module,
    }
}

#[test]
fn a_hit_on_its_own_body_has_its_handle_and_others_get_the_same_read_only_one() {
    let World3 {
        mut h,
        own,
        other,
        host,
        ..
    } = world3();
    let own_handle = h.world.get::<ModuleOwned>(own).unwrap().handle;

    let hit = first(&mut h, down_from(0.0)).unwrap();
    assert_eq!((hit.handle, hit.flags), (own_handle, 0));
    assert!((hit.distance - 9.5).abs() < 1e-4);
    assert!((hit.point[1] - 0.5).abs() < 1e-4);
    assert_eq!(hit.normal, [0.0, 1.0, 0.0]);

    let other_hit = first(&mut h, down_from(3.0)).unwrap();
    assert_eq!(other_hit.flags, HIT_FOREIGN);
    assert_eq!(
        h.table().state(other_hit.handle),
        Some(SlotState::Foreign(other))
    );
    // the same handle on a second query, and through a different query
    let again = first(&mut h, down_from(3.0)).unwrap();
    assert_eq!(again.handle, other_hit.handle);
    let overlapped = query(&mut h, QueryKind::Overlap, boxed([3.0, 0.0, 0.0], 0.2), 4).unwrap();
    assert_eq!(overlapped[0].handle, other_hit.handle);

    let host_hit = first(&mut h, down_from(6.0)).unwrap();
    assert_eq!(host_hit.flags, HIT_FOREIGN);
    assert_ne!(host_hit.handle, other_hit.handle);
    assert_eq!(h.table().foreign_count(), 2);
    // the holders are noted on the entities, never on its own
    assert_eq!(
        h.world.get::<ForeignHeld>(other).map(|held| held.0.len()),
        Some(1)
    );
    assert!(h.world.get::<ForeignHeld>(own).is_none());
    assert!(h.world.get::<ForeignHeld>(host).is_some());

    // a ray through all three, nearest first: own, other, host
    let along = ray([-5.0, 0.0, 0.0], [1.0, 0.0, 0.0], 100.0);
    let all = query(&mut h, QueryKind::RaycastAll, along, 8).unwrap();
    let handles: Vec<_> = all.iter().map(|hit| hit.handle).collect();
    assert_eq!(handles, [own_handle, other_hit.handle, host_hit.handle]);
    assert_eq!(
        all.iter().map(|hit| hit.flags).collect::<Vec<_>>(),
        [0, HIT_FOREIGN, HIT_FOREIGN]
    );
}

#[test]
fn reading_through_a_foreign_handle_works_and_every_write_is_rejected() {
    let World3 { mut h, other, .. } = world3();
    let foreign = first(&mut h, down_from(3.0)).unwrap().handle;

    let t: transform::Transform = get(&h, foreign, TRANSFORM_COMPONENT_ID).unwrap().unwrap();
    assert_eq!(t.translation, [3.0, 0.0, 0.0]);
    let m: mesh::Mesh = get(&h, foreign, MESH_COMPONENT_ID).unwrap().unwrap();
    assert_eq!(m.size[0], 2.0);
    // absent, not an error
    assert_eq!(
        get::<[f32; 6]>(&h, foreign, VELOCITY_COMPONENT_ID),
        Ok(None)
    );

    let before = h.entity_count();
    for (what, record) in [
        ("insert", insert_record(foreign, &transform_component())),
        ("remove", remove_record(foreign, &[TRANSFORM_COMPONENT_ID])),
        ("despawn", despawn_record(foreign)),
        ("spawn", spawn_record(foreign, &transform_component())),
    ] {
        // a good record first, so the rejection is of the whole buffer. a
        // rejected buffer frees the handles it spawned, so each gets a new one
        let fresh = h.take();
        let status = h.apply(&[spawn_record(fresh, &[]), record]);
        assert_eq!(
            (status.code, status.record),
            (STATUS_READ_ONLY_HANDLE, 1),
            "{what}"
        );
    }
    assert_eq!(h.entity_count(), before);
    assert_eq!(h.world.get::<Transform>(other).unwrap().translation.x, 3.0);
    assert_eq!(h.table().state(foreign), Some(SlotState::Foreign(other)));

    // DIRECT and MIRROR only ever see the module's own entities, so a
    // foreign one is never a row to set
    let q = register_direct(&mut h, &[(ACCESS_WITH, TRANSFORM_COMPONENT_ID)]);
    assert_eq!(bind(&mut h, q), 1);

    // releasing an own handle isn't allowed
    let own = first(&mut h, down_from(0.0)).unwrap().handle;
    assert_eq!(release(&mut h, own), Err(HANDLE_NOT_FOREIGN));
}

#[test]
fn a_foreign_despawn_is_one_notice_and_the_handle_goes_stale() {
    let World3 {
        mut h,
        other,
        host,
        other_module,
        ..
    } = world3();
    let foreign = first(&mut h, down_from(3.0)).unwrap().handle;
    let host_handle = first(&mut h, down_from(6.0)).unwrap().handle;
    assert_eq!(
        h.queued_notices(),
        [] as [terobit_v1_abi::handles::Handle; 0]
    );

    // the owning module despawns its entity
    h.world.entity_mut(other).despawn();
    drain(&mut h);
    drain(&mut h);
    assert_eq!(h.queued_notices(), [foreign]);
    assert_eq!(h.table().state(foreign), None, "the generation moved on");
    assert_eq!(
        get::<transform::Transform>(&h, foreign, TRANSFORM_COMPONENT_ID),
        Err(HANDLE_STALE)
    );
    assert_eq!(h.table().foreign_count(), 1);
    // the other module's own notice path is untouched by ours
    let log = h
        .world
        .resource_mut::<ModuleDespawnLog>()
        .take(other_module.id);
    assert_eq!(log.len(), 1);

    // the host's entity, likewise
    h.world.entity_mut(host).despawn();
    drain(&mut h);
    assert_eq!(h.queued_notices(), [foreign, host_handle]);
    assert_eq!(h.table().foreign_count(), 0);
    // nothing left in rapier, and the slots are free for reuse
    let live = h.table().live();
    h.tick(1);
    assert_eq!(first(&mut h, down_from(3.0)), None);
    assert_eq!(h.table().live(), live);
}

#[test]
fn a_released_handle_is_stale_gets_no_notice_and_a_new_hit_gets_a_new_one() {
    let World3 { mut h, other, .. } = world3();
    let foreign = first(&mut h, down_from(3.0)).unwrap().handle;
    let live = h.table().live();
    assert_eq!(release(&mut h, foreign), Ok(0));
    assert_eq!(h.table().live(), live - 1);
    assert_eq!(h.table().state(foreign), None);
    assert!(h.world.get::<ForeignHeld>(other).is_none(), "last holder");
    assert_eq!(release(&mut h, foreign), Err(HANDLE_STALE));
    assert_eq!(release(&mut h, NULL_HANDLE), Err(HANDLE_STALE));

    let again = first(&mut h, down_from(3.0)).unwrap().handle;
    assert_ne!(again, foreign);
    // despawned now: one notice, for the new handle only
    h.world.entity_mut(other).despawn();
    drain(&mut h);
    assert_eq!(h.queued_notices(), [again]);
}

#[test]
fn two_holders_each_keep_theirs_when_one_releases() {
    let World3 {
        mut h,
        other,
        mut other_module,
        ..
    } = world3();
    let mine = first(&mut h, down_from(3.0)).unwrap().handle;
    // a third module hits it too
    let mut third = HostState::new();
    let (theirs, _) = physics_query::handle_for(&mut h.world, third.id, &mut third.handles, other);
    assert_eq!(h.world.get::<ForeignHeld>(other).unwrap().0.len(), 2);
    assert_eq!(release(&mut h, mine), Ok(0));
    assert_eq!(
        h.world.get::<ForeignHeld>(other).unwrap().0,
        [(third.id, theirs)]
    );
    h.world.entity_mut(other).despawn();
    let mut notices = crate::owned::NoticeQueue::default();
    drain_despawns(&mut h.world, third.id, &mut third.handles, &mut notices);
    assert_eq!(notices.iter().copied().collect::<Vec<_>>(), [theirs]);
    drain(&mut h);
    assert_eq!(
        h.queued_notices(),
        [] as [terobit_v1_abi::handles::Handle; 0]
    );
    let _ = &mut other_module;
}

#[test]
fn past_the_foreign_cap_a_hit_comes_back_with_no_handle() {
    let mut h = Harness::with_physics();
    h.state.handles = HandleTable::with_caps(MAX_MODULE_HANDLES, 2);
    for x in [0.0, 2.0, 4.0] {
        host_block(&mut h, x);
    }
    h.tick(1);
    let row = boxed([2.0, 0.0, 0.0], 3.0);
    let hits = query(&mut h, QueryKind::Overlap, row, 8).unwrap();
    assert_eq!(hits.len(), 3);
    assert_eq!(hits[0].flags, HIT_FOREIGN);
    assert_eq!(hits[1].flags, HIT_FOREIGN);
    assert_eq!(
        (hits[2].handle, hits[2].flags),
        (NULL_HANDLE, HIT_FOREIGN | HIT_HANDLE_REFUSED)
    );
    // the point and distance are still there
    assert_eq!(hits[2].point, [4.0, 0.0, 0.0]);

    // releasing one makes room again: handles go out in hit order, so the
    // first hit gets a new one and the third is still refused
    let released = hits[0].handle;
    assert_eq!(release(&mut h, released), Ok(0));
    let hits = query(&mut h, QueryKind::Overlap, row, 8).unwrap();
    assert_eq!(hits[0].flags, HIT_FOREIGN);
    assert_ne!(hits[0].handle, released);
    assert_eq!(hits[1].flags, HIT_FOREIGN);
    assert_eq!(hits[2].flags, HIT_FOREIGN | HIT_HANDLE_REFUSED);
}

#[test]
fn foreign_handles_share_the_handle_budget() {
    let mut h = Harness::with_physics();
    // the pool takes 256 of the budget, so 257 leaves one slot
    h.state.handles = HandleTable::with_caps(257, 100);
    h.state.handles.set_pool_ptr(Some(0));
    h.state.handles.service_pool(&mut h.memory);
    host_block(&mut h, 0.0);
    host_block(&mut h, 3.0);
    h.tick(1);
    assert_eq!(first(&mut h, down_from(0.0)).unwrap().flags, HIT_FOREIGN);
    assert_eq!(
        first(&mut h, down_from(3.0)).unwrap().flags,
        HIT_FOREIGN | HIT_HANDLE_REFUSED
    );
}

#[test]
fn only_the_hits_that_fit_get_handles() {
    let mut h = Harness::with_physics();
    for x in [0.0, 2.0, 4.0] {
        host_block(&mut h, x);
    }
    h.tick(1);
    let along = ray([-5.0, 0.0, 0.0], [1.0, 0.0, 0.0], 100.0);
    let hits = query(&mut h, QueryKind::RaycastAll, along, 2).unwrap();
    assert_eq!(hits.len(), 2);
    assert_eq!(h.table().foreign_count(), 2);
    // a buffer with room for less than one hit
    assert_eq!(
        query(&mut h, QueryKind::RaycastAll, along, 0),
        Err(QUERY_BUFFER_TOO_SMALL)
    );
}

#[test]
fn the_per_stage_query_cap() {
    let World3 { mut h, .. } = world3();
    for _ in 0..MAX_PHYSICS_QUERIES_PER_STAGE {
        assert!(query(&mut h, QueryKind::Raycast, down_from(0.0), 1).is_ok());
    }
    assert_eq!(
        query(&mut h, QueryKind::Raycast, down_from(0.0), 1),
        Err(QUERY_LIMIT_REACHED)
    );
    assert_eq!(
        query(&mut h, QueryKind::Overlap, boxed([0.0; 3], 1.0), 1),
        Err(QUERY_LIMIT_REACHED)
    );
    // the next stage starts again
    h.state.physics_queries = 0;
    assert!(query(&mut h, QueryKind::Raycast, down_from(0.0), 1).is_ok());
}

#[test]
fn queries_share_a_budget_of_colliders_reached_each_stage() {
    let World3 { mut h, .. } = world3();
    // a ray along x reaches all three blocks
    let along = ray([-5.0, 0.0, 0.0], [1.0, 0.0, 0.0], 100.0);
    h.state.physics_query_budget = runtime_physics::QueryBudget::new(5);
    assert_eq!(
        query(&mut h, QueryKind::RaycastAll, along, 8).map(|hits| hits.len()),
        Ok(3)
    );
    assert_eq!(h.state.physics_query_budget.remaining(), 2);
    // the next one reaches more than is left: it fails and spends the rest
    assert_eq!(
        query(&mut h, QueryKind::RaycastAll, along, 8),
        Err(QUERY_LIMIT_REACHED)
    );
    assert_eq!(h.state.physics_query_budget.remaining(), 0);
    // and every later one fails before it runs, whatever it is
    assert_eq!(
        query(&mut h, QueryKind::Raycast, down_from(0.0), 1),
        Err(QUERY_LIMIT_REACHED)
    );
    // the refused one isn't counted against the call cap
    assert_eq!(h.state.physics_queries, 2);
}

#[test]
fn bad_requests_pointers_and_lengths_are_codes() {
    let World3 { mut h, .. } = world3();
    let ok = down_from(0.0);
    let bad: Vec<(&str, QueryKind, QueryRequest)> = vec![
        (
            "NaN origin",
            QueryKind::Raycast,
            QueryRequest {
                position: [f32::NAN, 0.0, 0.0],
                ..ok
            },
        ),
        (
            "infinite direction",
            QueryKind::Raycast,
            QueryRequest {
                direction: [0.0, f32::NEG_INFINITY, 0.0],
                ..ok
            },
        ),
        (
            "zero direction",
            QueryKind::RaycastAll,
            QueryRequest {
                direction: [0.0; 3],
                ..ok
            },
        ),
        (
            "too far",
            QueryKind::Raycast,
            QueryRequest {
                max_distance: 10_000.5,
                ..ok
            },
        ),
        (
            "negative distance",
            QueryKind::Raycast,
            QueryRequest {
                max_distance: -1.0,
                ..ok
            },
        ),
        (
            "NaN distance",
            QueryKind::Raycast,
            QueryRequest {
                max_distance: f32::NAN,
                ..ok
            },
        ),
        (
            "unknown flag",
            QueryKind::Raycast,
            QueryRequest {
                flags: QUERY_FLAG_ALL + 1,
                ..ok
            },
        ),
        (
            "stale exclude",
            QueryKind::Raycast,
            QueryRequest {
                flags: QUERY_FLAG_EXCLUDE,
                exclude: Handle {
                    slot: 9_999,
                    generation: 0,
                },
                ..ok
            },
        ),
        (
            "null exclude",
            QueryKind::Raycast,
            QueryRequest {
                flags: QUERY_FLAG_EXCLUDE,
                exclude: NULL_HANDLE,
                ..ok
            },
        ),
        (
            "unknown shape",
            QueryKind::Overlap,
            QueryRequest {
                shape: 4,
                ..boxed([0.0; 3], 1.0)
            },
        ),
        (
            "shape tag u32::MAX",
            QueryKind::Shapecast,
            QueryRequest {
                shape: u32::MAX,
                ..boxed([0.0; 3], 1.0)
            },
        ),
        ("zero size", QueryKind::Overlap, boxed([0.0; 3], 0.0)),
        ("huge size", QueryKind::Shapecast, boxed([0.0; 3], 1e6)),
        (
            "unused size",
            QueryKind::Overlap,
            QueryRequest {
                shape: COLLIDER_SHAPE_SPHERE,
                size: [1.0, 1.0, 0.0],
                ..ok
            },
        ),
        (
            "zero rotation",
            QueryKind::Overlap,
            QueryRequest {
                rotation: [0.0; 4],
                ..boxed([0.0; 3], 1.0)
            },
        ),
        (
            "NaN rotation",
            QueryKind::Shapecast,
            QueryRequest {
                rotation: [f32::NAN, 0.0, 0.0, 1.0],
                ..boxed([0.0; 3], 1.0)
            },
        ),
        (
            "shape cast zero direction",
            QueryKind::Shapecast,
            QueryRequest {
                direction: [0.0; 3],
                ..boxed([0.0; 3], 1.0)
            },
        ),
    ];
    for (what, kind, request) in bad {
        assert_eq!(
            query(&mut h, kind, request, 4),
            Err(QUERY_BAD_REQUEST),
            "{what}"
        );
        h.state.physics_queries = 0;
    }
    // a ray ignores the shape fields entirely
    let ray_with_junk = QueryRequest {
        shape: u32::MAX,
        size: [f32::NAN; 3],
        rotation: [f32::NAN; 4],
        ..ok
    };
    assert!(query(&mut h, QueryKind::Raycast, ray_with_junk, 1).is_ok());

    let mut memory = vec![0u8; MEMORY_LEN];
    let len = MEMORY_LEN as i32;
    let hit = QUERY_HIT_LEN as i32;
    for (what, request, hits, hits_len, code) in [
        (
            "request past the end",
            len - 10,
            HITS_AT,
            hit,
            QUERY_OUT_OF_BOUNDS,
        ),
        (
            "negative request pointer",
            -1,
            HITS_AT,
            hit,
            QUERY_OUT_OF_BOUNDS,
        ),
        (
            "hits past the end",
            REQUEST_AT,
            len - 10,
            hit,
            QUERY_OUT_OF_BOUNDS,
        ),
        (
            "negative hits length",
            REQUEST_AT,
            HITS_AT,
            -1,
            QUERY_OUT_OF_BOUNDS,
        ),
        (
            "i32::MAX hits length",
            REQUEST_AT,
            HITS_AT,
            i32::MAX,
            QUERY_OUT_OF_BOUNDS,
        ),
        (
            "hits pointer wrapping",
            REQUEST_AT,
            i32::MIN,
            hit,
            QUERY_OUT_OF_BOUNDS,
        ),
        (
            "hits under one",
            REQUEST_AT,
            HITS_AT,
            hit - 1,
            QUERY_BUFFER_TOO_SMALL,
        ),
    ] {
        memory.fill(0);
        let at = REQUEST_AT as usize;
        memory[at..at + QUERY_REQUEST_LEN].copy_from_slice(bytemuck::bytes_of(&ok));
        let result = raw_query(
            &mut h,
            QueryKind::Raycast,
            &mut memory,
            request,
            hits,
            hits_len,
        );
        assert_eq!(result, Err(code), "{what}");
        // nothing written on an error
        let out = (HITS_AT as usize)..(HITS_AT as usize + QUERY_HIT_LEN);
        assert!(memory[out].iter().all(|b| *b == 0), "{what}");
        h.state.physics_queries = 0;
    }

    // handle_get's own checks
    let own = first(&mut h, down_from(0.0)).unwrap().handle;
    assert_eq!(
        get::<[u8; 4]>(&h, own, TRANSFORM_COMPONENT_ID),
        Err(HANDLE_BAD_LENGTH)
    );
    assert_eq!(get::<[u8; 4]>(&h, own, 99), Err(HANDLE_UNKNOWN_COMPONENT));
    let mut memory = vec![0u8; 64];
    let code = physics_query::get(&h.world, &h.state.handles, &mut memory, own, 1, 60, 40)
        .map_err(|e| e.code());
    assert_eq!(code, Err(HANDLE_OUT_OF_BOUNDS));
    // a reserved handle from the pool names no entity
    let reserved = h.pool_entry(0);
    assert_eq!(
        get::<transform::Transform>(&h, reserved, TRANSFORM_COMPONENT_ID),
        Err(HANDLE_STALE)
    );
}

#[test]
fn flags_pick_sensors_hollow_rays_and_the_excluded_entity() {
    let mut h = Harness::with_physics();
    let sensor = h
        .world
        .spawn((
            PhysicsCollider::cuboid(0.5, 0.5, 0.5)
                .unwrap()
                .with_sensor(true),
            Transform::from_xyz(0.0, 2.0, 0.0),
        ))
        .id();
    let below = host_block(&mut h, 0.0);
    h.tick(1);
    let skip = first(&mut h, down_from(0.0)).unwrap();
    assert_eq!(h.table().entity_of(skip.handle), Some(below));
    let with_sensors = QueryRequest {
        flags: QUERY_FLAG_SENSORS,
        ..down_from(0.0)
    };
    let hit = first(&mut h, with_sensors).unwrap();
    assert_eq!(h.table().entity_of(hit.handle), Some(sensor));
    // exclude by the read-only handle just handed out
    let excluding = QueryRequest {
        flags: QUERY_FLAG_SENSORS | QUERY_FLAG_EXCLUDE,
        exclude: hit.handle,
        ..down_from(0.0)
    };
    assert_eq!(first(&mut h, excluding).unwrap().handle, skip.handle);
    // inside the block: solid hits at 0, hollow on the way out
    let inside = ray([0.0; 3], DOWN, 10.0);
    assert_eq!(first(&mut h, inside).unwrap().distance, 0.0);
    let hollow = QueryRequest {
        flags: QUERY_FLAG_HOLLOW,
        ..inside
    };
    assert!((first(&mut h, hollow).unwrap().distance - 0.5).abs() < 1e-4);
}

#[test]
fn a_query_before_a_tick_sees_the_last_one_and_after_sees_this_one() {
    let mut h = Harness::with_physics();
    h.world.resource_mut::<PhysicsSettings>().gravity = [0.0; 3];
    h.tick(1);
    // spawned by the module's own commands, as in pre-physics
    let mut c = transform_component_at([0.0, 0.0, 0.0]);
    c.extend(body_and_cube());
    let (handle, entity) = h.spawn(&c);
    // pre-physics: not in the world physics last stepped
    assert_eq!(first(&mut h, down_from(0.0)), None);
    h.tick(1);
    // post-physics: there
    assert_eq!(
        first(&mut h, down_from(0.0)).map(|hit| hit.handle),
        Some(handle)
    );
    // moved in pre-physics: still hit where it was until the tick
    h.world.get_mut::<Transform>(entity).unwrap().translation.x = 20.0;
    assert_eq!(
        first(&mut h, down_from(0.0)).map(|hit| hit.handle),
        Some(handle)
    );
    h.tick(1);
    assert_eq!(first(&mut h, down_from(0.0)), None);
    assert_eq!(
        first(&mut h, down_from(20.0)).map(|hit| hit.handle),
        Some(handle)
    );
    let _ = h.world.get::<PhysicsBody>(entity);
}

#[test]
fn without_physics_queries_are_unavailable() {
    let mut h = Harness::new();
    assert_eq!(
        query(&mut h, QueryKind::Raycast, down_from(0.0), 1),
        Err(QUERY_UNAVAILABLE)
    );
}

/// a guest that forwards to the query and handle calls, so they're tested
/// through the linker: `ray(request, hits_len)` writes hits at 4096,
/// `release(slot, generation)`, `get_t(slot, generation)` reads a Transform
/// to 8192
const GUEST: &str = r#"
(module
  (import "terobit_v1" "raycast" (func $raycast (param i32 i32 i32) (result i32)))
  (import "terobit_v1" "raycast_all" (func $raycast_all (param i32 i32 i32) (result i32)))
  (import "terobit_v1" "shapecast" (func $shapecast (param i32 i32 i32) (result i32)))
  (import "terobit_v1" "overlap" (func $overlap (param i32 i32 i32) (result i32)))
  (import "terobit_v1" "handle_get" (func $get (param i32 i32 i32 i32 i32) (result i32)))
  (import "terobit_v1" "handle_release" (func $release (param i32 i32) (result i32)))
  (memory (export "memory") 1)
  (func (export "ray") (param i32 i32) (result i32)
    local.get 0 i32.const 4096 local.get 1 call $raycast)
  (func (export "ray_all") (param i32 i32) (result i32)
    local.get 0 i32.const 4096 local.get 1 call $raycast_all)
  (func (export "cast") (param i32 i32) (result i32)
    local.get 0 i32.const 4096 local.get 1 call $shapecast)
  (func (export "over") (param i32 i32) (result i32)
    local.get 0 i32.const 4096 local.get 1 call $overlap)
  (func (export "release") (param i32 i32) (result i32)
    local.get 0 local.get 1 call $release)
  (func (export "get_t") (param i32 i32) (result i32)
    local.get 0 local.get 1 i32.const 1 i32.const 8192 i32.const 40 call $get))
"#;

#[test]
fn through_the_linker_no_argument_traps_and_the_count_resets_each_call() {
    let World3 { mut h, .. } = world3();
    let state = std::mem::replace(&mut h.state, HostState::new());
    let (mut store, instance) =
        crate::bench_support::wasm_guest(GUEST, state).unwrap_or_else(|e| panic!("{e}"));
    let memory = instance.get_memory(&mut store, "memory").unwrap();
    memory
        .write(&mut store, 1024, bytemuck::bytes_of(&down_from(3.0)))
        .unwrap();
    let mut call = |name: &str, a: i32, b: i32| {
        crate::bench_support::call(&mut store, &instance, &mut h.world, name, (a, b))
            .unwrap_or_else(|e| panic!("{name}({a}, {b}) trapped: {e}"))
    };
    assert_eq!(call("ray", 1024, 40), 1);
    for name in ["ray", "ray_all", "cast", "over"] {
        for (request, len) in [
            (-1, 40),
            (i32::MAX, 40),
            (65_530, 40),
            (1024, -1),
            (1024, i32::MIN),
            (1024, 0),
            (1024, i32::MAX),
        ] {
            assert!(call(name, request, len) < 0, "{name}({request}, {len})");
        }
    }
    for (slot, generation) in [(-1, -1), (0, 0), (i32::MAX, 7), (5, i32::MIN)] {
        assert!(call("release", slot, generation) < 0);
        assert!(call("get_t", slot, generation) < 0);
    }
    // read the foreign hit through the linker
    let hit: QueryHit = {
        let mut bytes = [0u8; QUERY_HIT_LEN];
        memory.read(&store, 4096, &mut bytes).unwrap();
        bytemuck::pod_read_unaligned(&bytes)
    };
    let mut call = |name: &str, a: i32, b: i32| {
        crate::bench_support::call(&mut store, &instance, &mut h.world, name, (a, b))
            .unwrap_or_else(|e| panic!("{name} trapped: {e}"))
    };
    assert_eq!(
        call(
            "get_t",
            hit.handle.slot as i32,
            hit.handle.generation as i32
        ),
        TRANSFORM_LEN
    );
    // a call per query up to the cap, every call a fresh stage: never
    // limited across calls
    for _ in 0..MAX_PHYSICS_QUERIES_PER_STAGE + 5 {
        assert_eq!(call("ray", 1024, 40), 1);
    }
    assert_eq!(
        call(
            "release",
            hit.handle.slot as i32,
            hit.handle.generation as i32
        ),
        0
    );
    let _ = MAX_QUERY_HITS;
}

const TRANSFORM_LEN: i32 = size_of::<transform::Transform>() as i32;

#[test]
fn query_hits_in_direct_reads_skip_foreign_entities() {
    let World3 { mut h, .. } = world3();
    first(&mut h, down_from(3.0)).unwrap();
    first(&mut h, down_from(6.0)).unwrap();
    // two foreign handles held, but only the module's own block is a row
    let q = register_direct(&mut h, &[(ACCESS_READ, TRANSFORM_COMPONENT_ID)]);
    assert_eq!(bind(&mut h, q), 1);
}
