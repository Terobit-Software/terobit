//! A whole physics tick (the pre-physics stage, `SyncIn`, the step,
//! `SyncOut`, the post-physics stage) for one module that owns 1,000 awake
//! bodies and mirrors their velocities and transforms, rewriting every
//! velocity each tick through MIRROR. Next to it the same bodies owned by
//! the host with no module, so the difference is the module's share; and
//! the contact routing of a tick where all 1,000 report landing.
//!
//! `cargo bench -p runtime_sandbox --bench physics_tick`

#![allow(
    missing_docs,
    reason = "criterion_main! generates an undocumented main"
)]
#![allow(clippy::print_stderr, reason = "a bench reports progress on stderr")]
#![allow(clippy::panic, reason = "a bench aborts on a broken fixture")]
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]

use std::time::{Duration, Instant};

use bevy::{
    app::{App, FixedUpdate},
    ecs::schedule::IntoScheduleConfigs,
    time::TimePlugin,
    transform::components::Transform,
};
use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use runtime_physics::{
    PhysicsBody, PhysicsCollider, PhysicsPlugin, PhysicsSystems, PhysicsVelocity, PhysicsWorld,
};
use runtime_sandbox::{
    HostState, RuntimeSandboxPlugin, SandboxSystems,
    bench_support::{self, load_module, module_memory, spawn_owned, with_module_state},
    contacts,
};
use terobit_v1_abi::{
    ecs::{
        components::{transform::TRANSFORM_COMPONENT_ID, velocity::VELOCITY_COMPONENT_ID},
        direct::{ACCESS_READ, ACCESS_WRITE},
        mirror::{MIRROR_HEADER_LEN, MIRROR_LEN_OFFSET},
    },
    endpoints,
};

const BODIES: usize = 1_000;
/// rows the guest's mirror holds, set up front so it never needs to grow
const CAPACITY: usize = 1_024;
const TERMS_AT: usize = 0;
const HEADER_AT: usize = 2_048;
const HANDLES_AT: usize = 4_096;
const VELOCITY_AT: usize = 16_384;
const VELOCITY_DIRTY_AT: usize = 49_152;
const TRANSFORM_AT: usize = 65_536;
const VELOCITY_LEN: usize = 24;

/// A guest that, in `main`, mirrors `Write<Velocity>, Read<Transform>` into
/// columns laid out up front, and in each pre-physics stage marks every row
/// of the velocity column dirty after bumping its linear y a hair, so the
/// writeback writes 1,000 velocities and physics takes them all.
fn guest() -> String {
    let words = CAPACITY / 64;
    format!(
        r#"(module
  (import "terobit_v1" "query_register" (func $register (param i32 i32) (result i32)))
  (import "terobit_v1" "mirror_register" (func $mirror (param i32 i32) (result i32)))
  (memory (export "memory") 3)
  (func (export "{pool}") (result i32) (i32.const 120000))
  (func (export "{commands}") (result i32) (i32.const 160000))
  (func (export "{commands_len}") (result i32) (i32.const 0))
  (func (export "{commands_clear}"))
  (func (export "{reserve}") (param i32 i32) (result i32) (i32.const -1))
  (func (export "{main}")
    (local $q i32)
    (i32.store (i32.const {TERMS_AT}) (i32.const {ACCESS_WRITE}))
    (i32.store (i32.const {t1}) (i32.const {VELOCITY_COMPONENT_ID}))
    (i32.store (i32.const {t2}) (i32.const {ACCESS_READ}))
    (i32.store (i32.const {t3}) (i32.const {TRANSFORM_COMPONENT_ID}))
    (local.set $q (call $register (i32.const {TERMS_AT}) (i32.const 16)))
    ;; capacity, handles, term count; then the two columns
    (i32.store (i32.const {HEADER_AT}) (i32.const {CAPACITY}))
    (i32.store (i32.const {h4}) (i32.const {HANDLES_AT}))
    (i32.store (i32.const {h8}) (i32.const 2))
    (i32.store (i32.const {c0}) (i32.const {VELOCITY_AT}))
    (i32.store (i32.const {c0d}) (i32.const {VELOCITY_DIRTY_AT}))
    (i32.store (i32.const {c1}) (i32.const {TRANSFORM_AT}))
    (i32.store (i32.const {c1d}) (i32.const 0))
    (drop (call $mirror (local.get $q) (i32.const {HEADER_AT}))))
  (func (export "{pre_physics}")
    (local $row i32) (local $at i32) (local $len i32)
    (local.set $len (i32.load (i32.const {len_at})))
    (block $done (loop $next
      (br_if $done (i32.ge_u (local.get $row) (local.get $len)))
      (local.set $at (i32.add (i32.const {VELOCITY_AT}) (i32.mul (local.get $row) (i32.const {VELOCITY_LEN}))))
      (f32.store (i32.add (local.get $at) (i32.const 4))
        (f32.add (f32.load (i32.add (local.get $at) (i32.const 4))) (f32.const 0.001)))
      (local.set $row (i32.add (local.get $row) (i32.const 1)))
      (br $next)))
    (memory.fill (i32.const {VELOCITY_DIRTY_AT}) (i32.const 255) (i32.const {dirty_len})))
  (func (export "{post_physics}"))
)"#,
        pool = endpoints::HANDLE_POOL_PTR_ENDPOINT,
        commands = endpoints::COMMANDS_PTR_ENDPOINT,
        commands_len = endpoints::COMMANDS_LEN_ENDPOINT,
        commands_clear = endpoints::COMMANDS_CLEAR_ENDPOINT,
        reserve = endpoints::MIRROR_RESERVE_ENDPOINT,
        main = endpoints::MAIN_ENTRYPOINT,
        pre_physics = endpoints::PRE_PHYSICS_ENTRYPOINT,
        post_physics = endpoints::POST_PHYSICS_ENTRYPOINT,
        t1 = TERMS_AT + 4,
        t2 = TERMS_AT + 8,
        t3 = TERMS_AT + 12,
        h4 = HEADER_AT + 4,
        h8 = HEADER_AT + 8,
        c0 = HEADER_AT + MIRROR_HEADER_LEN,
        c0d = HEADER_AT + MIRROR_HEADER_LEN + 4,
        c1 = HEADER_AT + MIRROR_HEADER_LEN + 8,
        c1d = HEADER_AT + MIRROR_HEADER_LEN + 12,
        len_at = HEADER_AT + MIRROR_LEN_OFFSET,
        dirty_len = words * 8,
    )
}

/// 1,000 spheres apart on a host ground, never sleeping
fn body(i: usize) -> (PhysicsBody, PhysicsCollider, Transform, PhysicsVelocity) {
    let (x, z) = (
        ((i % 32) as f32).mul_add(1.5, -24.0),
        ((i / 32) as f32).mul_add(1.5, -24.0),
    );
    (
        PhysicsBody::dynamic().with_can_sleep(false),
        PhysicsCollider::sphere(0.5).unwrap_or_else(|e| panic!("{e}")),
        Transform::from_xyz(x, 0.5, z),
        PhysicsVelocity::ZERO,
    )
}

fn app(module: bool) -> App {
    let mut app = App::new();
    app.add_plugins((TimePlugin, RuntimeSandboxPlugin, PhysicsPlugin::default()));
    app.configure_sets(
        FixedUpdate,
        (
            SandboxSystems::PrePhysics.before(PhysicsSystems::SyncIn),
            SandboxSystems::PostPhysics.after(PhysicsSystems::SyncOut),
        ),
    );
    app.world_mut().spawn((
        PhysicsBody::fixed(),
        PhysicsCollider::cuboid(60.0, 0.5, 60.0).unwrap_or_else(|e| panic!("{e}")),
        Transform::from_xyz(0.0, -0.5, 0.0),
    ));
    if module {
        // `main` registers the mirror; the next stage's sync fills it
        load_module(app.world_mut(), "mirror", &guest().into_bytes());
        with_module_state(app.world_mut(), 0, |world, state| {
            spawn_owned(world, state, BODIES, body);
        });
    } else {
        for i in 0..BODIES {
            app.world_mut().spawn(body(i));
        }
    }
    app.update();
    for _ in 0..30 {
        app.world_mut().run_schedule(FixedUpdate);
    }
    if module {
        assert_eq!(
            mirror_len(&mut app),
            BODIES as u32,
            "every body is mirrored"
        );
    }
    app
}

fn tick(c: &mut Criterion) {
    let mut group = c.benchmark_group("physics tick");
    group.sample_size(30);
    for module in [false, true] {
        let mut app = app(module);
        let name = if module {
            "one module mirroring its 1,000 bodies"
        } else {
            "1,000 host bodies, no module"
        };
        group.bench_function(name, |b| {
            b.iter(|| app.world_mut().run_schedule(FixedUpdate));
        });
    }
    group.finish();
}

fn routing(c: &mut Criterion) {
    let mut group = c.benchmark_group("contact routing");
    group.bench_function(BenchmarkId::new("one tick, landing", BODIES), |b| {
        b.iter_custom(|iters| {
            let mut total = Duration::ZERO;
            for _ in 0..iters {
                let mut world = bench_support::world();
                runtime_physics::test_support::add_physics(&mut world, true);
                let mut state = HostState::with_limits(4_096, 4_096, u64::MAX);
                spawn_owned(&mut world, &mut state, BODIES, |i| {
                    let (b, c, mut t, v) = body(i);
                    t.translation.y = 0.501;
                    (b, c.with_report_events(true), t, v)
                });
                world.spawn((
                    PhysicsCollider::cuboid(60.0, 0.5, 60.0).unwrap_or_else(|e| panic!("{e}")),
                    Transform::from_xyz(0.0, -0.5, 0.0),
                ));
                runtime_physics::test_support::step(&mut world);
                assert!(world.resource::<PhysicsWorld>().contact_events().len() >= BODIES);
                let at = Instant::now();
                contacts::route_tick(&mut world, &mut [&mut state]);
                total += at.elapsed();
                assert!(state.contacts().len() >= BODIES);
            }
            total
        });
    });
    group.finish();
}

criterion_group!(benches, tick, routing);
criterion_main!(benches);

/// rows in the guest's mirror
fn mirror_len(app: &mut App) -> u32 {
    let memory = module_memory(app.world_mut(), 0);
    let at = HEADER_AT + MIRROR_LEN_OFFSET;
    memory
        .get(at..at + 4)
        .and_then(|b| b.try_into().ok())
        .map_or_default(u32::from_le_bytes)
}
