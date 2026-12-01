//! the physics components through commands, DIRECT and MIRROR: round trips,
//! every rejection, the per-module caps, and bodies a module makes moving in
//! a world with physics

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]
#![allow(
    clippy::float_cmp,
    reason = "checks for an exact, bit-identical result"
)]
#![allow(
    clippy::many_single_char_names,
    reason = "short names for coordinates and fixtures"
)]
#![allow(
    clippy::suboptimal_flops,
    reason = "expected values are written as the formula they check"
)]
#![allow(
    clippy::too_many_lines,
    reason = "a table-driven test reads best as one function"
)]

use bevy::{math::Quat, transform::components::Transform};
use runtime_consts::physics::{
    MAX_MODULE_BODIES, MAX_MODULE_COLLIDERS, MAX_WORLD_MODULE_BODIES, MAX_WORLD_MODULE_COLLIDERS,
};
use runtime_physics::{
    PhysicsBody, PhysicsCollider, PhysicsExternalForce, PhysicsExternalImpulse, PhysicsSettings,
    PhysicsVelocity, PhysicsWorld, test_support::assert_consistent,
};
use terobit_v1_abi::{
    commands::{STATUS_BAD_COMPONENT, STATUS_LIMIT_REACHED},
    ecs::{
        components::{
            body::{
                self, BODY_KIND_DYNAMIC, BODY_KIND_FIXED, BODY_KIND_KINEMATIC_POSITION,
                LOCK_ROTATION_Y, LOCK_TRANSLATION_X, RIGID_BODY_COMPONENT_ID,
            },
            collider::{
                self, COLLIDER_COMPONENT_ID, COLLIDER_SHAPE_CAPSULE, COLLIDER_SHAPE_CUBOID,
                COLLIDER_SHAPE_CYLINDER, COLLIDER_SHAPE_SPHERE,
            },
            force::{self, EXTERNAL_FORCE_COMPONENT_ID, EXTERNAL_IMPULSE_COMPONENT_ID},
            velocity::{self, VELOCITY_COMPONENT_ID},
        },
        direct::{ACCESS_READ, ACCESS_WRITE, DIRECT_BAD_COMPONENT, DIRECT_OK},
    },
};

use super::{
    direct::{bind, read, register as register_direct, write},
    mirror::{START, mirror, row_of, sync, writeback},
    *,
};
use crate::{bench_support::spawn_owned, mirror::vec_guest::VecGuest, owned::ModuleOwned};

const DT: f32 = 1.0 / 60.0;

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

fn abi_collider(shape: u32, size: [f32; 3]) -> collider::Collider {
    collider::Collider {
        shape,
        size,
        density: 1.0,
        friction: 0.5,
        restitution: 0.0,
        sensor: 0,
        memberships: u32::MAX,
        filter: u32::MAX,
        report_events: 0,
    }
}

fn abi_cube(half: f32) -> collider::Collider {
    abi_collider(COLLIDER_SHAPE_CUBOID, [half; 3])
}

fn abi_velocity(linear: [f32; 3], angular: [f32; 3]) -> velocity::Velocity {
    velocity::Velocity { linear, angular }
}

fn transform_with(translation: [f32; 3], rotation: [f32; 4], scale: [f32; 3]) -> Vec<u8> {
    component(
        TRANSFORM_COMPONENT_ID,
        transform::Transform {
            translation,
            rotation,
            scale,
        },
    )
}

/// a record with `id` and exactly `bytes`, of any length
fn raw(id: u32, bytes: &[u8]) -> Vec<u8> {
    let mut out = id.to_le_bytes().to_vec();
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(bytes);
    out
}

/// a fixed 100 m slab whose top is at y = 0
fn ground(h: &mut Harness) -> (Handle, Entity) {
    let mut c = transform_component_at([0.0, -0.5, 0.0]);
    c.extend(component(
        RIGID_BODY_COMPONENT_ID,
        abi_body(BODY_KIND_FIXED),
    ));
    c.extend(component(
        COLLIDER_COMPONENT_ID,
        abi_collider(COLLIDER_SHAPE_CUBOID, [50.0, 0.5, 50.0]),
    ));
    h.spawn(&c)
}

/// a dynamic 1 m cube, 1 kg, with a velocity, at `at`
fn cube(h: &mut Harness, at: [f32; 3]) -> (Handle, Entity) {
    let mut c = transform_component_at(at);
    c.extend(component(
        RIGID_BODY_COMPONENT_ID,
        abi_body(BODY_KIND_DYNAMIC),
    ));
    c.extend(component(COLLIDER_COMPONENT_ID, abi_cube(0.5)));
    c.extend(component(
        VELOCITY_COMPONENT_ID,
        abi_velocity([0.0; 3], [0.0; 3]),
    ));
    h.spawn(&c)
}

fn no_gravity(h: &mut Harness) {
    h.world.resource_mut::<PhysicsSettings>().gravity = [0.0; 3];
}

fn linvel(h: &Harness, entity: Entity) -> [f32; 3] {
    let physics = h.world.resource::<PhysicsWorld>();
    let handle = physics.body_handle(entity).unwrap();
    physics
        .rapier()
        .bodies
        .get(handle)
        .unwrap()
        .linvel()
        .to_array()
}

fn sleeping(h: &Harness, entity: Entity) -> bool {
    let physics = h.world.resource::<PhysicsWorld>();
    let handle = physics.body_handle(entity).unwrap();
    physics.rapier().bodies.get(handle).unwrap().is_sleeping()
}

fn y(h: &Harness, entity: Entity) -> f32 {
    h.world.get::<Transform>(entity).unwrap().translation.y
}

fn close(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3)
}

// round trips

#[test]
fn every_physics_component_round_trips_through_insert_get_set_and_remove() {
    let mut h = Harness::new();
    let body = body::RigidBody {
        kind: BODY_KIND_KINEMATIC_POSITION,
        gravity_scale: -2.5,
        linear_damping: 1.0,
        angular_damping: 100.0,
        locked_axes: LOCK_TRANSLATION_X | LOCK_ROTATION_Y,
        ccd: 1,
        can_sleep: 0,
    };
    let collider = collider::Collider {
        shape: COLLIDER_SHAPE_CAPSULE,
        size: [0.5, 0.25, 0.0],
        density: 3.0,
        friction: 0.0,
        restitution: 1.0,
        sensor: 1,
        memberships: 0b0101,
        filter: 0,
        report_events: 0,
    };
    let velocity = abi_velocity([1.0, -2.0, 3.0], [0.5, 0.0, -0.5]);
    let force = force::ExternalForce {
        force: [10.0, 0.0, 0.0],
        torque: [0.0, 0.0, 1.0],
    };
    let impulse = force::ExternalImpulse {
        linear: [0.0, 5.0, 0.0],
        angular: [1.0, 0.0, 0.0],
    };
    let mut c = component(RIGID_BODY_COMPONENT_ID, body);
    c.extend(component(COLLIDER_COMPONENT_ID, collider));
    c.extend(component(VELOCITY_COMPONENT_ID, velocity));
    c.extend(component(EXTERNAL_FORCE_COMPONENT_ID, force));
    c.extend(component(EXTERNAL_IMPULSE_COMPONENT_ID, impulse));
    let (handle, entity) = h.spawn(&c);
    // the body and collider require a Transform
    assert_eq!(h.world.get::<Transform>(entity), Some(&Transform::IDENTITY));

    let ids = [
        RIGID_BODY_COMPONENT_ID,
        COLLIDER_COMPONENT_ID,
        VELOCITY_COMPONENT_ID,
        EXTERNAL_FORCE_COMPONENT_ID,
        EXTERNAL_IMPULSE_COMPONENT_ID,
    ];
    let q = register_direct(&mut h, &ids.map(|id| (ACCESS_WRITE, id)));
    assert_eq!(bind(&mut h, q), 1);
    assert_eq!(read(&h, q, 0, RIGID_BODY_COMPONENT_ID), Ok(body));
    assert_eq!(read(&h, q, 0, COLLIDER_COMPONENT_ID), Ok(collider));
    assert_eq!(read(&h, q, 0, VELOCITY_COMPONENT_ID), Ok(velocity));
    assert_eq!(read(&h, q, 0, EXTERNAL_FORCE_COMPONENT_ID), Ok(force));
    assert_eq!(read(&h, q, 0, EXTERNAL_IMPULSE_COMPONENT_ID), Ok(impulse));

    // DIRECT set, then get sees it
    let body2 = abi_body(BODY_KIND_DYNAMIC);
    let collider2 = abi_collider(COLLIDER_SHAPE_CYLINDER, [2.0, 1.0, 0.0]);
    let velocity2 = abi_velocity([0.0; 3], [0.0, 9.0, 0.0]);
    let force2 = force::ExternalForce {
        force: [0.0; 3],
        torque: [0.0; 3],
    };
    let impulse2 = force::ExternalImpulse {
        linear: [-1.0, 0.0, 0.0],
        angular: [0.0; 3],
    };
    assert_eq!(
        write(&mut h, q, 0, RIGID_BODY_COMPONENT_ID, body2),
        DIRECT_OK
    );
    assert_eq!(
        write(&mut h, q, 0, COLLIDER_COMPONENT_ID, collider2),
        DIRECT_OK
    );
    assert_eq!(
        write(&mut h, q, 0, VELOCITY_COMPONENT_ID, velocity2),
        DIRECT_OK
    );
    assert_eq!(
        write(&mut h, q, 0, EXTERNAL_FORCE_COMPONENT_ID, force2),
        DIRECT_OK
    );
    assert_eq!(
        write(&mut h, q, 0, EXTERNAL_IMPULSE_COMPONENT_ID, impulse2),
        DIRECT_OK
    );
    assert_eq!(read(&h, q, 0, RIGID_BODY_COMPONENT_ID), Ok(body2));
    assert_eq!(read(&h, q, 0, COLLIDER_COMPONENT_ID), Ok(collider2));
    assert_eq!(read(&h, q, 0, VELOCITY_COMPONENT_ID), Ok(velocity2));
    assert_eq!(read(&h, q, 0, EXTERNAL_FORCE_COMPONENT_ID), Ok(force2));
    assert_eq!(read(&h, q, 0, EXTERNAL_IMPULSE_COMPONENT_ID), Ok(impulse2));
    // the host holds what was set
    assert_eq!(
        h.world.get::<PhysicsBody>(entity),
        Some(&PhysicsBody::dynamic())
    );
    assert_eq!(
        h.world.get::<PhysicsCollider>(entity),
        Some(&PhysicsCollider::cylinder(2.0, 1.0).unwrap())
    );

    // INSERT replaces
    let status = h.apply(&[insert_record(
        handle,
        &component(
            COLLIDER_COMPONENT_ID,
            abi_collider(COLLIDER_SHAPE_SPHERE, [4.0, 0.0, 0.0]),
        ),
    )]);
    assert_eq!(status, CommandStatus::OK);
    assert_eq!(
        h.world.get::<PhysicsCollider>(entity),
        Some(&PhysicsCollider::sphere(4.0).unwrap())
    );

    // REMOVE takes each away, and leaves the Transform
    let status = h.apply(&[remove_record(handle, &ids)]);
    assert_eq!(status, CommandStatus::OK);
    let e = h.world.entity(entity);
    assert!(!e.contains::<PhysicsBody>());
    assert!(!e.contains::<PhysicsCollider>());
    assert!(!e.contains::<PhysicsVelocity>());
    assert!(!e.contains::<PhysicsExternalForce>());
    assert!(!e.contains::<PhysicsExternalImpulse>());
    assert!(e.contains::<Transform>());
}

// rejections

/// every value a module must not send, by component
fn bad_components() -> Vec<(&'static str, Vec<u8>)> {
    let mut bad = Vec::new();
    let body = |f: fn(&mut body::RigidBody)| {
        let mut b = abi_body(BODY_KIND_DYNAMIC);
        f(&mut b);
        component(RIGID_BODY_COMPONENT_ID, b)
    };
    bad.push(("unknown body kind", body(|b| b.kind = 4)));
    bad.push(("body kind u32::MAX", body(|b| b.kind = u32::MAX)));
    bad.push(("NaN gravity scale", body(|b| b.gravity_scale = f32::NAN)));
    bad.push((
        "infinite gravity scale",
        body(|b| b.gravity_scale = f32::INFINITY),
    ));
    bad.push(("gravity scale 11", body(|b| b.gravity_scale = 11.0)));
    bad.push(("negative damping", body(|b| b.linear_damping = -0.1)));
    bad.push((
        "infinite angular damping",
        body(|b| b.angular_damping = f32::INFINITY),
    ));
    bad.push(("damping over the max", body(|b| b.angular_damping = 100.5)));
    bad.push(("an unknown lock bit", body(|b| b.locked_axes = 1 << 6)));
    bad.push(("every lock bit", body(|b| b.locked_axes = u32::MAX)));
    bad.push(("ccd 2", body(|b| b.ccd = 2)));
    bad.push(("can sleep 2", body(|b| b.can_sleep = 2)));

    let collider = |f: fn(&mut collider::Collider)| {
        let mut c = abi_cube(0.5);
        f(&mut c);
        component(COLLIDER_COMPONENT_ID, c)
    };
    bad.push(("unknown shape", collider(|c| c.shape = 4)));
    bad.push(("NaN size", collider(|c| c.size[1] = f32::NAN)));
    bad.push(("infinite size", collider(|c| c.size[2] = f32::INFINITY)));
    bad.push(("zero size", collider(|c| c.size[0] = 0.0)));
    bad.push(("negative size", collider(|c| c.size[0] = -1.0)));
    bad.push(("size under the min", collider(|c| c.size[0] = 0.009)));
    bad.push(("size over the max", collider(|c| c.size[0] = 1_000.5)));
    bad.push((
        "a sphere's unused size",
        collider(|c| {
            c.shape = COLLIDER_SHAPE_SPHERE;
            c.size = [1.0, 1.0, 0.0];
        }),
    ));
    bad.push((
        "a capsule's unused size",
        collider(|c| {
            c.shape = COLLIDER_SHAPE_CAPSULE;
            c.size = [1.0, 1.0, 0.5];
        }),
    ));
    bad.push((
        "-0 in a sphere's unused size",
        collider(|c| {
            c.shape = COLLIDER_SHAPE_SPHERE;
            c.size = [1.0, -0.0, 0.0];
        }),
    ));
    bad.push((
        "NaN in a cylinder's unused size",
        collider(|c| {
            c.shape = COLLIDER_SHAPE_CYLINDER;
            c.size = [1.0, 1.0, f32::NAN];
        }),
    ));
    bad.push(("zero density", collider(|c| c.density = 0.0)));
    bad.push(("NaN density", collider(|c| c.density = f32::NAN)));
    bad.push(("density over the max", collider(|c| c.density = 1e6)));
    bad.push(("negative friction", collider(|c| c.friction = -1.0)));
    bad.push(("restitution 2", collider(|c| c.restitution = 2.0)));
    bad.push((
        "infinite restitution",
        collider(|c| c.restitution = f32::INFINITY),
    ));
    bad.push(("sensor 2", collider(|c| c.sensor = 2)));

    for id in [
        VELOCITY_COMPONENT_ID,
        EXTERNAL_FORCE_COMPONENT_ID,
        EXTERNAL_IMPULSE_COMPONENT_ID,
    ] {
        let vectors = |a: [f32; 3], b: [f32; 3]| raw(id, bytemuck::cast_slice(&[a, b]));
        bad.push((
            "NaN in the first vector",
            vectors([f32::NAN, 0.0, 0.0], [0.0; 3]),
        ));
        bad.push((
            "infinity in the second vector",
            vectors([0.0; 3], [0.0, 0.0, f32::NEG_INFINITY]),
        ));
        bad.push((
            "a first vector too long",
            vectors([1e9, 1e9, 1e9], [0.0; 3]),
        ));
        bad.push((
            "a second vector too long",
            vectors([0.0; 3], [f32::MAX, 0.0, 0.0]),
        ));
    }

    // the wrong length for every component
    for (id, len) in [
        (RIGID_BODY_COMPONENT_ID, size_of::<body::RigidBody>()),
        (COLLIDER_COMPONENT_ID, size_of::<collider::Collider>()),
        (VELOCITY_COMPONENT_ID, 24),
        (EXTERNAL_FORCE_COMPONENT_ID, 24),
        (EXTERNAL_IMPULSE_COMPONENT_ID, 24),
    ] {
        bad.push(("one byte short", raw(id, &vec![0; len - 1])));
        bad.push(("one byte long", raw(id, &vec![0; len + 1])));
        bad.push(("empty", raw(id, &[])));
    }
    bad
}

#[test]
fn every_bad_value_rejects_the_whole_buffer() {
    for (what, bad) in bad_components() {
        let mut h = Harness::new();
        let (existing, entity) = h.spawn(&transform_component());
        let entities = h.entity_count();
        let good = h.take();
        let fresh = h.take();
        let status = h.apply(&[
            spawn_record(
                good,
                &component(RIGID_BODY_COMPONENT_ID, abi_body(BODY_KIND_DYNAMIC)),
            ),
            insert_record(existing, &component(COLLIDER_COMPONENT_ID, abi_cube(1.0))),
            spawn_record(fresh, &bad),
        ]);
        assert_eq!(
            (status.code, status.record),
            (STATUS_BAD_COMPONENT, 2),
            "{what}"
        );
        assert_eq!(h.entity_count(), entities, "{what}: a spawn was applied");
        assert!(
            !h.world.entity(entity).contains::<PhysicsCollider>(),
            "{what}: an insert was applied"
        );
    }
}

#[test]
fn every_bad_value_is_refused_by_direct_set() {
    let mut h = Harness::new();
    let mut c = component(RIGID_BODY_COMPONENT_ID, abi_body(BODY_KIND_DYNAMIC));
    c.extend(component(COLLIDER_COMPONENT_ID, abi_cube(0.5)));
    c.extend(component(
        VELOCITY_COMPONENT_ID,
        abi_velocity([0.0; 3], [0.0; 3]),
    ));
    c.extend(component(EXTERNAL_FORCE_COMPONENT_ID, [0.0f32; 6]));
    c.extend(component(EXTERNAL_IMPULSE_COMPONENT_ID, [0.0f32; 6]));
    let (_, entity) = h.spawn(&c);
    let before = (
        *h.world.get::<PhysicsBody>(entity).unwrap(),
        *h.world.get::<PhysicsCollider>(entity).unwrap(),
    );
    let ids = [
        RIGID_BODY_COMPONENT_ID,
        COLLIDER_COMPONENT_ID,
        VELOCITY_COMPONENT_ID,
        EXTERNAL_FORCE_COMPONENT_ID,
        EXTERNAL_IMPULSE_COMPONENT_ID,
    ];
    let q = register_direct(&mut h, &ids.map(|id| (ACCESS_WRITE, id)));
    assert_eq!(bind(&mut h, q), 1);
    for (what, record) in bad_components() {
        // only the right-sized ones reach the decode; the rest are BAD_LENGTH
        let id = u32::from_le_bytes([record[0], record[1], record[2], record[3]]);
        let data = &record[8..];
        let mut memory = vec![0u8; 4096];
        memory[64..64 + data.len()].copy_from_slice(data);
        let code = super::direct::set(&mut h, &memory, q, 0, id, 64, data.len() as i32);
        assert!(code < 0, "{what} was accepted");
        if crate::commands::util::decode_components::ComponentKind::from_id(id)
            .is_ok_and(|kind| kind.size() == data.len())
        {
            assert_eq!(code, DIRECT_BAD_COMPONENT, "{what}");
        }
    }
    let after = (
        *h.world.get::<PhysicsBody>(entity).unwrap(),
        *h.world.get::<PhysicsCollider>(entity).unwrap(),
    );
    assert_eq!(before, after);
}

// caps

/// `n` module entities with `bundle`, bound without commands
fn owned_with<B: bevy::ecs::bundle::Bundle>(
    h: &mut Harness,
    n: usize,
    bundle: impl Fn() -> B,
) -> Vec<(Handle, Entity)> {
    spawn_owned(&mut h.world, &mut h.state, n, |_| bundle())
        .into_iter()
        .map(|entity| (h.world.get::<ModuleOwned>(entity).unwrap().handle, entity))
        .collect()
}

fn body_record() -> Vec<u8> {
    component(RIGID_BODY_COMPONENT_ID, abi_body(BODY_KIND_DYNAMIC))
}

fn collider_record() -> Vec<u8> {
    component(COLLIDER_COMPONENT_ID, abi_cube(0.5))
}

#[test]
fn a_buffer_crossing_the_body_cap_by_its_own_inserts_is_rejected_whole() {
    let mut h = Harness::new();
    let cap = MAX_MODULE_BODIES as usize;
    let plain = owned_with(&mut h, cap + 1, Transform::default);
    let records: Vec<_> = plain
        .iter()
        .map(|(handle, _)| insert_record(*handle, &body_record()))
        .collect();
    let status = h.apply(&records);
    assert_eq!(
        (status.code, status.record),
        (STATUS_LIMIT_REACHED, cap as u32)
    );
    let mut bodies = h.world.query::<&PhysicsBody>();
    assert_eq!(bodies.iter(&h.world).count(), 0, "nothing was applied");

    // exactly the cap is fine
    let status = h.apply(&records[..cap]);
    assert_eq!(status, CommandStatus::OK);
    assert_eq!(bodies.iter(&h.world).count(), cap);
}

#[test]
fn all_modules_together_are_capped_too() {
    let mut h = Harness::new();
    // other modules own all but one body and one collider of the world's
    // caps; the host's don't count
    let other = |i: u32| ModuleOwned {
        module: crate::owned::ModuleId::next(),
        handle: Handle {
            slot: i,
            generation: 0,
        },
    };
    for i in 0..MAX_WORLD_MODULE_BODIES - 1 {
        h.world.spawn((PhysicsBody::dynamic(), other(i)));
    }
    for i in 0..MAX_WORLD_MODULE_COLLIDERS - 1 {
        h.world
            .spawn((PhysicsCollider::cuboid(0.5, 0.5, 0.5).unwrap(), other(i)));
    }
    h.world.spawn(PhysicsBody::dynamic());
    h.world.spawn(PhysicsCollider::sphere(1.0).unwrap());

    let (a, b) = (h.take(), h.take());
    let status = h.apply(&[
        spawn_record(a, &body_record()),
        spawn_record(b, &body_record()),
    ]);
    assert_eq!((status.code, status.record), (STATUS_LIMIT_REACHED, 1));
    let (a, b) = (h.take(), h.take());
    let status = h.apply(&[
        spawn_record(a, &collider_record()),
        spawn_record(b, &collider_record()),
    ]);
    assert_eq!((status.code, status.record), (STATUS_LIMIT_REACHED, 1));
    // one of each is the cap
    let a = h.take();
    let mut both = body_record();
    both.extend(collider_record());
    assert_eq!(h.apply(&[spawn_record(a, &both)]), CommandStatus::OK);
}

#[test]
fn the_body_cap_counts_what_the_module_has_and_what_the_buffer_changes() {
    let mut h = Harness::new();
    let cap = MAX_MODULE_BODIES as usize;
    let bodies = owned_with(&mut h, cap - 1, PhysicsBody::dynamic);
    // another module's bodies and the host's don't count
    h.world.spawn(PhysicsBody::dynamic());
    h.world.spawn((
        PhysicsBody::dynamic(),
        ModuleOwned {
            module: crate::owned::ModuleId::next(),
            handle: Handle {
                slot: 0,
                generation: 0,
            },
        },
    ));

    // one more is the cap; two more cross it at the second
    let (a, b) = (h.take(), h.take());
    let status = h.apply(&[
        spawn_record(a, &body_record()),
        spawn_record(b, &body_record()),
    ]);
    assert_eq!((status.code, status.record), (STATUS_LIMIT_REACHED, 1));
    let a = h.take();
    assert_eq!(
        h.apply(&[spawn_record(a, &body_record())]),
        CommandStatus::OK
    );

    // at the cap: replacing a body adds none, and a collider isn't a body
    let (handle, _) = bodies[0];
    let mut both = body_record();
    both.extend(collider_record());
    assert_eq!(h.apply(&[insert_record(handle, &both)]), CommandStatus::OK);

    // despawn one, spawn one: fine. remove one, insert one: fine
    let fresh = h.take();
    let status = h.apply(&[
        despawn_record(bodies[1].0),
        spawn_record(fresh, &body_record()),
        remove_record(bodies[2].0, &[RIGID_BODY_COMPONENT_ID]),
        insert_record(bodies[3].0, &body_record()),
        insert_record(bodies[2].0, &body_record()),
    ]);
    assert_eq!(status, CommandStatus::OK);

    // but spawning first, at the cap, crosses it before the despawn
    let fresh = h.take();
    let status = h.apply(&[
        spawn_record(fresh, &body_record()),
        despawn_record(bodies[4].0),
    ]);
    assert_eq!((status.code, status.record), (STATUS_LIMIT_REACHED, 0));

    // a spawn then despawn of a body in one buffer leaves the count alone
    let fresh = h.take();
    let status = h.apply(&[
        despawn_record(bodies[4].0),
        spawn_record(fresh, &body_record()),
        despawn_record(fresh),
    ]);
    assert_eq!(status, CommandStatus::OK);
    let fresh = h.take();
    assert_eq!(
        h.apply(&[spawn_record(fresh, &body_record())]),
        CommandStatus::OK
    );
    let owned = h
        .world
        .query::<(&ModuleOwned, &PhysicsBody)>()
        .iter(&h.world)
        .filter(|(o, _)| o.module == h.state.id)
        .count();
    assert_eq!(owned, cap);
}

#[test]
fn the_collider_cap_is_counted_the_same_way() {
    let mut h = Harness::new();
    let cap = MAX_MODULE_COLLIDERS as usize;
    let plain = owned_with(&mut h, cap - 1, || PhysicsCollider::sphere(1.0).unwrap());
    let (a, b) = (h.take(), h.take());
    // a body on its own isn't a collider
    let status = h.apply(&[
        spawn_record(a, &body_record()),
        spawn_record(b, &collider_record()),
    ]);
    assert_eq!(status, CommandStatus::OK);
    let c = h.take();
    let status = h.apply(&[spawn_record(c, &collider_record())]);
    assert_eq!((status.code, status.record), (STATUS_LIMIT_REACHED, 0));
    let status = h.apply(&[
        remove_record(plain[0].0, &[COLLIDER_COMPONENT_ID]),
        insert_record(a, &collider_record()),
    ]);
    assert_eq!(status, CommandStatus::OK);
}

// with physics

#[test]
fn a_module_body_falls_lands_and_its_despawn_frees_rapier() {
    let mut h = Harness::with_physics();
    let (_, floor) = ground(&mut h);
    // scale is ignored: the collider sets the size
    let mut c = transform_with([0.0, 5.0, 0.0], [0.0, 0.0, 0.0, 1.0], [3.0; 3]);
    c.extend(body_record());
    c.extend(collider_record());
    let (handle, entity) = h.spawn(&c);
    h.tick(1);
    assert_consistent(&mut h.world);
    assert_eq!(h.world.resource::<PhysicsWorld>().body_count(), 2);
    h.tick(240);
    let landed = y(&h, entity);
    assert!((landed - 0.5).abs() < 0.05, "{landed}");
    assert_eq!(
        h.world.get::<Transform>(entity).unwrap().scale.to_array(),
        [3.0; 3]
    );

    assert_eq!(h.apply(&[despawn_record(handle)]), CommandStatus::OK);
    assert_consistent(&mut h.world);
    let physics = h.world.resource::<PhysicsWorld>();
    assert_eq!((physics.body_count(), physics.collider_count()), (1, 1));
    assert!(physics.body_handle(floor).is_some());
    h.tick(1);
    assert_consistent(&mut h.world);
}

#[test]
fn an_impulse_applies_once_and_a_force_every_tick_until_removed() {
    let mut h = Harness::with_physics();
    no_gravity(&mut h);
    let (handle, entity) = cube(&mut h, [0.0; 3]);
    h.tick(1);

    // 1 kg: 2 N·s is 2 m/s, once
    let push = component(
        EXTERNAL_IMPULSE_COMPONENT_ID,
        force::ExternalImpulse {
            linear: [2.0, 0.0, 0.0],
            angular: [0.0; 3],
        },
    );
    assert_eq!(h.apply(&[insert_record(handle, &push)]), CommandStatus::OK);
    h.tick(1);
    assert!(close(linvel(&h, entity), [2.0, 0.0, 0.0]));
    // physics reset it, and DIRECT reads the reset
    let q = register_direct(&mut h, &[(ACCESS_READ, EXTERNAL_IMPULSE_COMPONENT_ID)]);
    assert_eq!(bind(&mut h, q), 1);
    let read_back: force::ExternalImpulse = read(&h, q, 0, EXTERNAL_IMPULSE_COMPONENT_ID).unwrap();
    assert_eq!(read_back.linear, [0.0; 3]);
    h.tick(10);
    assert!(close(linvel(&h, entity), [2.0, 0.0, 0.0]));

    // 1 N backwards for 30 ticks: -0.5 m/s, then nothing once removed
    let pull = component(
        EXTERNAL_FORCE_COMPONENT_ID,
        force::ExternalForce {
            force: [-1.0, 0.0, 0.0],
            torque: [0.0; 3],
        },
    );
    assert_eq!(h.apply(&[insert_record(handle, &pull)]), CommandStatus::OK);
    h.tick(30);
    assert!(close(linvel(&h, entity), [2.0 - 30.0 * DT, 0.0, 0.0]));
    let status = h.apply(&[remove_record(handle, &[EXTERNAL_FORCE_COMPONENT_ID])]);
    assert_eq!(status, CommandStatus::OK);
    h.tick(30);
    assert!(close(linvel(&h, entity), [2.0 - 30.0 * DT, 0.0, 0.0]));
}

#[test]
fn velocity_reads_after_sync_out_and_writes_before_sync_in_through_direct() {
    let mut h = Harness::with_physics();
    let (_, entity) = cube(&mut h, [0.0, 100.0, 0.0]);
    h.tick(10);
    let q = register_direct(&mut h, &[(ACCESS_WRITE, VELOCITY_COMPONENT_ID)]);
    assert_eq!(bind(&mut h, q), 1);
    // falling for ten ticks
    let v: velocity::Velocity = read(&h, q, 0, VELOCITY_COMPONENT_ID).unwrap();
    assert_eq!(v.linear, linvel(&h, entity));
    assert!(
        (v.linear[1] - -9.81 * 10.0 * DT).abs() < 1e-3,
        "{:?}",
        v.linear
    );

    // thrown up: the next tick starts from it
    let up = abi_velocity([0.0, 20.0, 0.0], [0.0; 3]);
    assert_eq!(write(&mut h, q, 0, VELOCITY_COMPONENT_ID, up), DIRECT_OK);
    h.tick(1);
    assert!(close(linvel(&h, entity), [0.0, 20.0 - 9.81 * DT, 0.0]));
    let v: velocity::Velocity = read(&h, q, 0, VELOCITY_COMPONENT_ID).unwrap();
    assert_eq!(v.linear, linvel(&h, entity));
}

#[test]
fn mirrors_pick_up_physics_writes_every_tick_and_write_velocity_before_the_next() {
    let mut h = Harness::with_physics();
    let (handle, entity) = cube(&mut h, [0.0, 100.0, 0.0]);
    let mut g = VecGuest::new(START);
    let q = mirror(
        &mut h,
        &mut g,
        &[
            (ACCESS_READ, TRANSFORM_COMPONENT_ID),
            (ACCESS_WRITE, VELOCITY_COMPONENT_ID),
        ],
    );
    sync(&mut h, &mut g);
    let row = row_of(&g, q, handle).unwrap();
    for _ in 0..5 {
        h.tick(1);
        sync(&mut h, &mut g);
        let t: transform::Transform = g.value(q, 0, row);
        let v: velocity::Velocity = g.value(q, 1, row);
        assert_eq!(t.translation[1], y(&h, entity));
        assert_eq!(v.linear, linvel(&h, entity));
    }

    // written back after a stage, it is the velocity of the next tick
    g.set_value(q, 1, row, abi_velocity([3.0, 0.0, 0.0], [0.0; 3]), true);
    writeback(&mut h, &mut g);
    h.tick(1);
    assert!(close(linvel(&h, entity), [3.0, -9.81 * DT, 0.0]));
    sync(&mut h, &mut g);
    let v: velocity::Velocity = g.value(q, 1, row);
    assert_eq!(v.linear, linvel(&h, entity));
}

#[test]
fn writing_back_an_unchanged_transform_and_velocity_isnt_a_teleport() {
    let mut h = Harness::with_physics();
    ground(&mut h);
    // turned about Y, so its rotation isn't a trivial one
    let turn = Quat::from_rotation_y(0.7).to_array();
    let mut c = transform_with([0.0, 0.6, 0.0], turn, [1.0; 3]);
    c.extend(body_record());
    c.extend(collider_record());
    c.extend(component(
        VELOCITY_COMPONENT_ID,
        abi_velocity([0.0; 3], [0.0; 3]),
    ));
    let (handle, entity) = h.spawn(&c);
    for _ in 0..600 {
        h.tick(1);
        if sleeping(&h, entity) {
            break;
        }
    }
    assert!(sleeping(&h, entity), "it never fell asleep");
    let before = *h.world.get::<Transform>(entity).unwrap();

    let mut g = VecGuest::new(START);
    let q = mirror(
        &mut h,
        &mut g,
        &[
            (ACCESS_WRITE, TRANSFORM_COMPONENT_ID),
            (ACCESS_WRITE, VELOCITY_COMPONENT_ID),
        ],
    );
    sync(&mut h, &mut g);
    let row = row_of(&g, q, handle).unwrap();
    // the module hands every row out mutably, changing nothing
    g.mark(q, 0, row);
    g.mark(q, 1, row);
    writeback(&mut h, &mut g);
    assert_eq!(g.header(q).written, 2);
    h.tick(1);
    // a teleport, or a new velocity, would have woken it
    assert!(sleeping(&h, entity), "the writeback woke the body");
    assert_eq!(*h.world.get::<Transform>(entity).unwrap(), before);
}

#[test]
fn a_transform_write_teleports_a_dynamic_body_and_moves_a_kinematic_one() {
    let mut h = Harness::with_physics();
    no_gravity(&mut h);
    let (_, dynamic) = cube(&mut h, [0.0; 3]);
    // far enough apart that they never touch
    let mut c = transform_component_at([0.0, 0.0, -20.0]);
    c.extend(component(
        RIGID_BODY_COMPONENT_ID,
        abi_body(BODY_KIND_KINEMATIC_POSITION),
    ));
    c.extend(collider_record());
    let (_, kinematic) = h.spawn(&c);
    let q = register_direct(&mut h, &[(ACCESS_WRITE, VELOCITY_COMPONENT_ID)]);
    assert_eq!(bind(&mut h, q), 1);
    assert_eq!(
        write(
            &mut h,
            q,
            0,
            VELOCITY_COMPONENT_ID,
            abi_velocity([1.0, 0.0, 0.0], [0.0; 3])
        ),
        DIRECT_OK
    );
    h.tick(1);

    let q = register_direct(&mut h, &[(ACCESS_WRITE, TRANSFORM_COMPONENT_ID)]);
    assert_eq!(bind(&mut h, q), 2);
    let rows = [dynamic, kinematic].map(|entity| {
        let handle = h.world.get::<ModuleOwned>(entity).unwrap().handle;
        h.table()
            .bound_slots()
            .position(|(h, _)| h == handle)
            .unwrap() as i32
    });
    let to = |x: f32| transform::Transform {
        translation: [x, 0.0, 10.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
    };
    assert_eq!(
        write(&mut h, q, rows[0], TRANSFORM_COMPONENT_ID, to(50.0)),
        DIRECT_OK
    );
    assert_eq!(
        write(&mut h, q, rows[1], TRANSFORM_COMPONENT_ID, to(-50.0)),
        DIRECT_OK
    );
    h.tick(1);
    // teleported, keeping its velocity
    let moved = h.world.get::<Transform>(dynamic).unwrap().translation;
    assert!(close(moved.to_array(), [50.0 + DT, 0.0, 10.0]), "{moved}");
    assert!(close(linvel(&h, dynamic), [1.0, 0.0, 0.0]));
    // followed its Transform there in one tick
    let physics = h.world.resource::<PhysicsWorld>();
    let k = physics
        .rapier()
        .bodies
        .get(physics.body_handle(kinematic).unwrap())
        .unwrap();
    assert!(close(k.translation().to_array(), [-50.0, 0.0, 10.0]));
}

#[test]
fn removing_the_body_leaves_a_fixed_collider_and_rapier_stays_consistent() {
    let mut h = Harness::with_physics();
    let (handle, entity) = cube(&mut h, [0.0, 3.0, 0.0]);
    h.tick(5);
    let status = h.apply(&[remove_record(handle, &[RIGID_BODY_COMPONENT_ID])]);
    assert_eq!(status, CommandStatus::OK);
    h.tick(5);
    assert_consistent(&mut h.world);
    let physics = h.world.resource::<PhysicsWorld>();
    assert_eq!((physics.body_count(), physics.collider_count()), (0, 1));
    let status = h.apply(&[insert_record(handle, &body_record())]);
    assert_eq!(status, CommandStatus::OK);
    h.tick(5);
    assert_consistent(&mut h.world);
    assert!(
        h.world
            .resource::<PhysicsWorld>()
            .body_handle(entity)
            .is_some()
    );
}

#[test]
fn a_rotation_already_unit_length_is_decoded_bit_for_bit() {
    use crate::commands::util::decode_components::{Decoded, decode_component};

    // a unit rotation that normalizing again would change in the last bits,
    // as many of rapier's are. physics compares bits, so the renormalized
    // one would be a teleport
    let unit = (1..100_000)
        .map(|i| Quat::from_rotation_y(i as f32 * 1e-4).to_array())
        .find(|q| bevy::math::Vec4::from_array(*q).normalize().to_array() != *q)
        .unwrap_or_else(|| panic!("every rotation renormalizes to itself"));
    let t = transform::Transform {
        translation: [1.0, 2.0, 3.0],
        rotation: unit,
        scale: [1.0; 3],
    };
    let Ok(Decoded::Transform(decoded)) =
        decode_component(TRANSFORM_COMPONENT_ID, bytemuck::bytes_of(&t))
    else {
        panic!("a unit rotation was refused");
    };
    assert_eq!(decoded.rotation.to_array(), unit);

    // one that isn't unit length is still normalized
    let t = transform::Transform {
        rotation: [0.0, 0.0, 0.0, 2.0],
        ..t
    };
    let Ok(Decoded::Transform(decoded)) =
        decode_component(TRANSFORM_COMPONENT_ID, bytemuck::bytes_of(&t))
    else {
        panic!("a scaled rotation was refused");
    };
    assert_eq!(decoded.rotation, Quat::IDENTITY);
}
