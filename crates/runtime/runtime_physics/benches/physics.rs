//! what physics costs, piece by piece. numbers are in docs/PHYSICS.md,
//! "Benches".
//!
//! - `step`: one whole tick (`SyncIn`, the step with the crowd check and
//!   contact collection, `SyncOut`) of 1,000 and 10,000 awake bodies, each
//!   resting on the ground on its own, never sleeping
//! - `sync`: `SyncIn` with every body's velocity written, and `SyncOut` after a
//!   step moved every body; per body is the time over 1,000
//! - `query`: one raycast, `raycast_all`, shapecast and overlap into the spike
//!   scene, settled
//! - `contacts`: the tick 1,000 bodies land on the ground in, with and without
//!   every collider reporting events
//! - `hostile`: one module's worst scenes at its caps, after the guards (see
//!   docs/PHYSICS.md, "Hostile load"; the `hostile` example prints their
//!   contact pairs and memory too): the tick a pile of 1,024 at one point is
//!   spawned in, a packed block of 1,024 that never sleeps, a stack of 1,024,
//!   1,024 CCD spheres at the speed cap, and one stage of 1,024 `raycast_all`s
//!   against the query budget
//!
//! `cargo bench -p runtime_physics --features test-support --bench physics`

#![allow(
    missing_docs,
    reason = "criterion_main! generates an undocumented main"
)]
#![allow(clippy::print_stderr, reason = "a bench reports progress on stderr")]
#![allow(clippy::panic, reason = "a bench aborts on a broken fixture")]
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]
#![allow(
    clippy::many_single_char_names,
    reason = "short names for coordinates and fixtures"
)]
#![allow(
    clippy::too_many_lines,
    reason = "a table-driven test reads best as one function"
)]

use std::time::{Duration, Instant};

use bevy_ecs::prelude::World;
use bevy_transform::components::Transform;
use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion};
use runtime_physics::{
    test_support, ColliderShape, OverlapRequest, PhysicsBody, PhysicsCollider, PhysicsVelocity,
    PhysicsWorld, QueryFilterSpec, QueryShape, RayRequest, ShapeCastRequest,
};

fn world() -> World {
    let mut world = World::new();
    test_support::add_physics(&mut world, true);
    world
}

fn ground(world: &mut World, half: f32) {
    world.spawn((
        PhysicsBody::fixed(),
        PhysicsCollider::cuboid(half, 0.5, half).unwrap_or_else(|e| panic!("{e}")),
        Transform::from_xyz(0.0, -0.5, 0.0),
    ));
}

/// `n` spheres in a square grid 1.5 m apart, resting on the ground, never
/// sleeping, with a velocity and reporting events if asked
fn awake(n: u32, height: f32, report: bool) -> World {
    let mut world = world();
    let side = (n as f32).sqrt().ceil() as u32;
    ground(&mut world, side as f32 + 10.0);
    for i in 0..n {
        let (x, z) = ((i % side) as f32 * 1.5, (i / side) as f32 * 1.5);
        world.spawn((
            PhysicsBody::dynamic().with_can_sleep(false),
            PhysicsCollider::sphere(0.5)
                .unwrap_or_else(|e| panic!("{e}"))
                .with_report_events(report),
            Transform::from_xyz(
                (side as f32).mul_add(-0.75, x),
                height,
                (side as f32).mul_add(-0.75, z),
            ),
            PhysicsVelocity::ZERO,
        ));
    }
    world
}

fn step(c: &mut Criterion) {
    let mut group = c.benchmark_group("step");
    group.sample_size(20);
    for n in [1_000, 10_000] {
        let mut world = awake(n, 0.5, false);
        // settled onto the ground
        for _ in 0..30 {
            test_support::step(&mut world);
        }
        group.bench_function(BenchmarkId::new("awake bodies", n), |b| {
            b.iter(|| test_support::step(&mut world));
        });
    }
    group.finish();
}

fn sync(c: &mut Criterion) {
    let mut group = c.benchmark_group("sync");
    let n = 1_000;
    let mut world = awake(n, 0.5, false);
    for _ in 0..30 {
        test_support::step(&mut world);
    }
    let mut round = 0.0f32;
    group.bench_function(BenchmarkId::new("in, velocity written", n), |b| {
        b.iter_custom(|iters| {
            let mut total = Duration::ZERO;
            for _ in 0..iters {
                round += 0.001;
                let mut velocities = world.query::<&mut PhysicsVelocity>();
                for mut v in velocities.iter_mut(&mut world) {
                    *v = PhysicsVelocity::new([0.0, round, 0.0], [0.0; 3])
                        .unwrap_or_else(|e| panic!("{e}"));
                }
                let at = Instant::now();
                test_support::sync_in(&mut world);
                total += at.elapsed();
            }
            total
        });
    });
    group.bench_function(BenchmarkId::new("out, every body moved", n), |b| {
        b.iter_custom(|iters| {
            let mut total = Duration::ZERO;
            for _ in 0..iters {
                test_support::rapier_step(&mut world);
                let at = Instant::now();
                test_support::sync_out(&mut world);
                total += at.elapsed();
            }
            total
        });
    });
    group.finish();
}

fn query(c: &mut Criterion) {
    let mut group = c.benchmark_group("query");
    // the spike scene: 1,000 boxes and balls, settled
    let mut world = awake(1_000, 0.5, false);
    for _ in 0..60 {
        test_support::step(&mut world);
    }
    let physics = world.resource::<PhysicsWorld>();
    let filter = QueryFilterSpec::default();
    let ray = RayRequest::new([-30.0, 0.5, 0.1], [1.0, 0.0, 0.0], 100.0, true, filter)
        .unwrap_or_else(|e| panic!("{e}"));
    let down = RayRequest::new([0.1, 20.0, 0.1], [0.0, -1.0, 0.0], 100.0, true, filter)
        .unwrap_or_else(|e| panic!("{e}"));
    let ball = QueryShape::new(
        ColliderShape::Sphere { radius: 0.3 },
        [0.1, 20.0, 0.1],
        [0.0, 0.0, 0.0, 1.0],
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let cast = ShapeCastRequest::new(ball, [0.0, -1.0, 0.0], 100.0, filter)
        .unwrap_or_else(|e| panic!("{e}"));
    let area = QueryShape::new(
        ColliderShape::Cuboid {
            half_extents: [3.0, 2.0, 3.0],
        },
        [0.0, 0.5, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let overlap = OverlapRequest::new(area, filter);
    group.bench_function("raycast down", |b| b.iter(|| physics.raycast(&down)));
    group.bench_function("raycast_all along a row", |b| {
        b.iter(|| physics.raycast_all(&ray));
    });
    group.bench_function("shapecast down", |b| b.iter(|| physics.shapecast(&cast)));
    group.bench_function("overlap 6 x 4 x 6 m", |b| {
        b.iter(|| physics.overlap(&overlap));
    });
    group.finish();
}

fn contacts(c: &mut Criterion) {
    let mut group = c.benchmark_group("contacts");
    group.sample_size(20);
    for report in [false, true] {
        let name = if report { "reporting" } else { "not reporting" };
        group.bench_function(BenchmarkId::new("1,000 landing", name), |b| {
            b.iter_batched_ref(
                // just above the ground: they all touch it in the next tick
                || awake(1_000, 0.501, report),
                |world| {
                    test_support::step(world);
                    world.resource::<PhysicsWorld>().contact_events().len()
                },
                criterion::BatchSize::LargeInput,
            );
        });
    }
    group.finish();
}

fn cube() -> PhysicsCollider {
    PhysicsCollider::cuboid(0.5, 0.5, 0.5).unwrap_or_else(|e| panic!("{e}"))
}

/// a world with a ground and `n` of `bundle(i)`
fn scene<B: bevy_ecs::bundle::Bundle>(n: u32, bundle: impl Fn(u32) -> B) -> World {
    let mut world = world();
    ground(&mut world, 100.0);
    for i in 0..n {
        world.spawn(bundle(i));
    }
    world
}

fn hostile(c: &mut Criterion) {
    let n = runtime_consts::physics::MAX_MODULE_BODIES;
    let mut group = c.benchmark_group("hostile");
    group.sample_size(20);
    group.bench_function(BenchmarkId::new("pile, the tick it appears", n), |b| {
        b.iter_batched_ref(
            || {
                scene(n, |_| {
                    (
                        PhysicsBody::dynamic(),
                        cube(),
                        Transform::from_xyz(0.0, 5.0, 0.0),
                    )
                })
            },
            test_support::step,
            criterion::BatchSize::LargeInput,
        );
    });
    let side = (n as f32).cbrt().ceil() as u32;
    let mut block = scene(n, |i| {
        let (x, y, z) = (i % side, (i / side) % side, i / (side * side));
        (
            PhysicsBody::dynamic().with_can_sleep(false),
            cube(),
            Transform::from_xyz(x as f32, 0.5 + y as f32, z as f32),
        )
    });
    let mut stack = scene(n, |i| {
        (
            PhysicsBody::dynamic(),
            cube(),
            Transform::from_xyz(0.0, 0.5 + i as f32, 0.0),
        )
    });
    let mut ccd = scene(n, |i| {
        let (x, y) = (
            ((i % 64) as f32).mul_add(1.2, -38.0),
            ((i / 64) as f32).mul_add(1.2, 1.0),
        );
        (
            PhysicsBody::dynamic().with_ccd(true),
            PhysicsCollider::sphere(0.1).unwrap_or_else(|e| panic!("{e}")),
            PhysicsVelocity::new([0.0, 0.0, 399.0], [0.0; 3]).unwrap_or_else(|e| panic!("{e}")),
            Transform::from_xyz(x, y, -20.0),
        )
    });
    for i in 0..64 {
        ccd.spawn((
            PhysicsCollider::cuboid(50.0, 50.0, 0.05).unwrap_or_else(|e| panic!("{e}")),
            Transform::from_xyz(0.0, 50.0, (i as f32).mul_add(0.5, 10.0)),
        ));
    }
    for (name, world) in [
        ("packed block, never sleeping", &mut block),
        ("stack", &mut stack),
        ("ccd spheres at 399 m/s", &mut ccd),
    ] {
        test_support::step(world);
        group.bench_function(BenchmarkId::new(name, n), |b| {
            b.iter(|| test_support::step(world));
        });
    }

    // a line of bodies and twice as many fixed colliders, and a stage of
    // the worst query through all of them, against a stage's budget
    let mut line = scene(n, |i| {
        (
            PhysicsBody::fixed(),
            cube(),
            Transform::from_xyz(i as f32, 1.0, 0.0),
        )
    });
    for i in 0..n * 2 {
        line.spawn((
            PhysicsCollider::cuboid(0.2, 0.2, 0.2).unwrap_or_else(|e| panic!("{e}")),
            Transform::from_xyz((i as f32).mul_add(0.5, 0.25), 1.0, 0.0),
        ));
    }
    test_support::step(&mut line);
    let physics = line.resource::<PhysicsWorld>();
    let ray = RayRequest::new(
        [-1.0, 1.0, 0.0],
        [1.0, 0.0, 0.0],
        runtime_consts::physics::MAX_RAY_LENGTH,
        true,
        QueryFilterSpec::default(),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    group.bench_function("a stage of raycast_all through 3,072 colliders", |b| {
        b.iter(|| {
            let mut budget = runtime_physics::QueryBudget::new(
                runtime_consts::physics::MAX_PHYSICS_QUERY_COLLIDERS_PER_STAGE,
            );
            let mut answered = 0;
            for _ in 0..runtime_consts::physics::MAX_PHYSICS_QUERIES_PER_STAGE {
                if budget.remaining() == 0 {
                    break;
                }
                if physics.raycast_all_within(&ray, &mut budget).is_ok() {
                    answered += 1;
                }
            }
            answered
        });
    });
    group.finish();
}

criterion_group!(benches, step, sync, query, contacts, hostile);
criterion_main!(benches);
