//! MIRROR sync and writeback against DIRECT, for one query over
//! `Write<Transform>` at 1k, 50k and 1M rows.
//!
//! Each scenario is timed without its setup (changing the world, marking the
//! guest's rows dirty):
//!
//! - read: nothing changed; MIRROR syncs and writes back with nothing to do,
//!   DIRECT binds and reads every row with `get_range`
//! - all: the host changed every row and the module writes every row; MIRROR
//!   syncs and writes back, DIRECT binds, reads and writes every row
//! - 1%: the same for every 100th row; DIRECT binds and does `get` and `set` on
//!   those rows only
//!
//! `cargo bench -p runtime_sandbox --bench mirror`

#![allow(
    missing_docs,
    reason = "criterion_main! generates an undocumented main"
)]
#![allow(clippy::print_stderr, reason = "a bench reports progress on stderr")]
#![allow(clippy::panic, reason = "a bench aborts on a broken fixture")]
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]
#![allow(
    clippy::too_many_lines,
    reason = "a table-driven test reads best as one function"
)]

use std::time::{Duration, Instant};

use bevy::{
    ecs::{entity::Entity, world::World},
    transform::components::Transform,
};
use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion};
use runtime_sandbox::{
    bench_support, direct,
    mirror::{sync_mirrors, vec_guest::VecGuest, writeback_mirrors, ModuleView},
    HostState,
};
use terobit_v1_abi::ecs::{
    components::transform::{self, TRANSFORM_COMPONENT_ID},
    direct::{QueryTerm, ACCESS_WRITE},
    mirror::dirty_words,
};

const SIZES: [usize; 3] = [1_000, 50_000, 1_000_000];
const TRANSFORM_LEN: usize = size_of::<transform::Transform>();

#[derive(Clone, Copy)]
enum Scenario {
    Read,
    All,
    OnePercent,
}

impl Scenario {
    const fn name(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::All => "all",
            Self::OnePercent => "1%",
        }
    }

    /// Whether row or entity `i` takes part.
    const fn picks(self, i: usize) -> bool {
        match self {
            Self::Read => false,
            Self::All => true,
            Self::OnePercent => i.is_multiple_of(100),
        }
    }
}

struct Setup {
    world: World,
    state: HostState,
    entities: Vec<Entity>,
    query: u32,
}

fn setup(n: usize) -> Setup {
    let mut world = bench_support::world();
    let mut state = HostState::with_limits(n as u32 + 1_024, n as u32 + 1_024, u64::MAX);
    let entities = bench_support::spawn_owned(&mut world, &mut state, n, |i| {
        Transform::from_xyz(i as f32, 0.0, 0.0)
    });
    let term = QueryTerm {
        access: ACCESS_WRITE,
        component: TRANSFORM_COMPONENT_ID,
    };
    let (_, _, queries, _) = state.parts_mut();
    let query = match queries.register(bytemuck::bytes_of(&term)) {
        Ok(q) => q,
        Err(e) => panic!("register: {e}"),
    };
    Setup {
        world,
        state,
        entities,
        query,
    }
}

/// Changes the picked entities' transforms, as host systems would.
fn host_changes(s: &mut Setup, scenario: Scenario, round: f32) {
    for (i, entity) in s.entities.iter().enumerate() {
        if scenario.picks(i)
            && let Some(mut t) = s.world.get_mut::<Transform>(*entity)
        {
            t.translation.y = round;
        }
    }
}

fn sync(s: &mut Setup, guest: &mut VecGuest) {
    let (module, table, queries, mirrors) = s.state.parts_mut();
    let view = ModuleView {
        module,
        table,
        queries,
    };
    if let Err(e) = sync_mirrors(&mut s.world, &view, mirrors, guest, false) {
        panic!("sync: {e}");
    }
}

fn writeback(s: &mut Setup, guest: &mut VecGuest) {
    let (module, table, queries, mirrors) = s.state.parts_mut();
    let view = ModuleView {
        module,
        table,
        queries,
    };
    writeback_mirrors(&mut s.world, &view, mirrors, &mut guest.memory, false);
}

/// Marks the picked rows dirty, as the SDK's `iter_mut` would.
fn guest_writes(guest: &mut VecGuest, query: u32, scenario: Scenario) {
    let len = guest.header(query).len as usize;
    let dirty = guest.column(query, 0).dirty_ptr;
    for word in 0..dirty_words(len) {
        let mut bits = 0u64;
        for bit in 0..64 {
            let row = word * 64 + bit;
            if row < len && scenario.picks(row) {
                bits |= 1 << bit;
            }
        }
        guest.write(dirty + word as u32 * 8, &bits.to_le_bytes());
    }
}

fn mirror(c: &mut Criterion) {
    let mut group = c.benchmark_group("mirror");
    group.sample_size(10);
    group.measurement_time(Duration::from_secs(4));
    for n in SIZES {
        let mut s = setup(n);
        let mut guest = VecGuest::new(64);
        let header = {
            let (_, _, queries, _) = s.state.parts_mut();
            let terms = queries.terms(s.query).map_or_default(<[_]>::to_vec);
            guest.add_mirror(s.query, &terms)
        };
        {
            let (_, _, _, mirrors) = s.state.parts_mut();
            mirrors.register(s.query, header);
        }
        // the first, full sync isn't part of any scenario
        let first = Instant::now();
        sync(&mut s, &mut guest);
        eprintln!("mirror/first full sync/{n}: {:?}", first.elapsed());

        for scenario in [Scenario::Read, Scenario::All, Scenario::OnePercent] {
            let mut round = 0.0;
            group.bench_function(
                BenchmarkId::new(format!("sync/{}", scenario.name()), n),
                |b| {
                    b.iter_custom(|iters| {
                        let mut total = Duration::ZERO;
                        for _ in 0..iters {
                            round += 1.0;
                            host_changes(&mut s, scenario, round);
                            let start = Instant::now();
                            sync(&mut s, &mut guest);
                            total += start.elapsed();
                        }
                        total
                    });
                },
            );
            group.bench_function(
                BenchmarkId::new(format!("writeback/{}", scenario.name()), n),
                |b| {
                    b.iter_custom(|iters| {
                        let mut total = Duration::ZERO;
                        for _ in 0..iters {
                            guest_writes(&mut guest, s.query, scenario);
                            let start = Instant::now();
                            writeback(&mut s, &mut guest);
                            total += start.elapsed();
                        }
                        total
                    });
                },
            );
        }
    }
    group.finish();
}

fn direct(c: &mut Criterion) {
    let mut group = c.benchmark_group("direct");
    group.sample_size(10);
    group.measurement_time(Duration::from_secs(4));
    for n in SIZES {
        let mut s = setup(n);
        let mut memory = vec![0u8; n * TRANSFORM_LEN + 64];
        let q = s.query as i32;
        let id = TRANSFORM_COMPONENT_ID as i32;
        for scenario in [Scenario::Read, Scenario::All, Scenario::OnePercent] {
            let mut round = 0.0;
            group.bench_function(BenchmarkId::new(scenario.name(), n), |b| {
                b.iter_custom(|iters| {
                    let mut total = Duration::ZERO;
                    for _ in 0..iters {
                        round += 1.0;
                        host_changes(&mut s, scenario, round);
                        let start = Instant::now();
                        let (module, table, queries, _) = s.state.parts_mut();
                        let rows = match direct::bind(queries, &mut s.world, module, table, q) {
                            Ok(rows) => rows,
                            Err(e) => panic!("bind: {e}"),
                        };
                        let rows = rows as usize;
                        let ok = |r: Result<i32, direct::DirectError>| {
                            if let Err(e) = r {
                                panic!("direct call: {e}");
                            }
                        };
                        match scenario {
                            Scenario::Read | Scenario::All => {
                                // in chunks of the per call cap
                                let mut first = 0;
                                while first < rows {
                                    let count = (rows - first).min(1_024);
                                    let len = (count * TRANSFORM_LEN) as i32;
                                    let at = (first * TRANSFORM_LEN) as i32;
                                    ok(direct::get_range(
                                        queries,
                                        &s.world,
                                        table,
                                        &mut memory,
                                        q,
                                        id,
                                        first as i32,
                                        count as i32,
                                        at,
                                        len,
                                    ));
                                    if matches!(scenario, Scenario::All) {
                                        ok(direct::set_range(
                                            queries,
                                            &mut s.world,
                                            table,
                                            &memory,
                                            q,
                                            id,
                                            first as i32,
                                            count as i32,
                                            at,
                                            len,
                                        ));
                                    }
                                    first += count;
                                }
                            }
                            Scenario::OnePercent => {
                                for row in (0..rows).step_by(100) {
                                    let at = (row * TRANSFORM_LEN) as i32;
                                    let len = TRANSFORM_LEN as i32;
                                    ok(direct::get(
                                        queries,
                                        &s.world,
                                        table,
                                        &mut memory,
                                        q,
                                        row as i32,
                                        id,
                                        at,
                                        len,
                                    ));
                                    ok(direct::set(
                                        queries,
                                        &mut s.world,
                                        table,
                                        &memory,
                                        q,
                                        row as i32,
                                        id,
                                        at,
                                        len,
                                    ));
                                }
                            }
                        }
                        total += start.elapsed();
                    }
                    total
                });
            });
        }
    }
    group.finish();
}

criterion_group!(benches, mirror, direct, direct_wasm);
criterion_main!(benches);

/// A guest that drives DIRECT through real host calls. `setup` registers
/// `Write<Transform>`; `read`, `all` and `pct` bind it and copy rows through
/// a 1,024 row buffer at 65536, as a module would.
const DIRECT_GUEST: &str = r#"
(module
  (import "terobit_v1" "query_register" (func $register (param i32 i32) (result i32)))
  (import "terobit_v1" "view_bind" (func $bind (param i32) (result i32)))
  (import "terobit_v1" "get" (func $get (param i32 i32 i32 i32 i32) (result i32)))
  (import "terobit_v1" "set" (func $set (param i32 i32 i32 i32 i32) (result i32)))
  (import "terobit_v1" "get_range" (func $get_range (param i32 i32 i32 i32 i32 i32) (result i32)))
  (import "terobit_v1" "set_range" (func $set_range (param i32 i32 i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 2)
  (global $q (mut i32) (i32.const 0))

  (func (export "setup") (param i32 i32) (result i32)
    (i32.store (i32.const 0) (i32.const 2))
    (i32.store (i32.const 4) (i32.const 1))
    (global.set $q (call $register (i32.const 0) (i32.const 8)))
    (global.get $q))

  ;; every row through get_range, and set_range if $write; returns the sum of codes
  (func $sweep (param $write i32) (result i32)
    (local $rows i32) (local $first i32) (local $n i32) (local $err i32)
    (local.set $rows (call $bind (global.get $q)))
    (block $done
      (loop $next
        (br_if $done (i32.ge_u (local.get $first) (local.get $rows)))
        (local.set $n (i32.sub (local.get $rows) (local.get $first)))
        (if (i32.gt_u (local.get $n) (i32.const 1024)) (then (local.set $n (i32.const 1024))))
        (local.set $err (i32.or (local.get $err)
          (call $get_range (global.get $q) (i32.const 1) (local.get $first) (local.get $n)
            (i32.const 65536) (i32.mul (local.get $n) (i32.const 40)))))
        (if (local.get $write) (then
          (local.set $err (i32.or (local.get $err)
            (call $set_range (global.get $q) (i32.const 1) (local.get $first) (local.get $n)
              (i32.const 65536) (i32.mul (local.get $n) (i32.const 40)))))))
        (local.set $first (i32.add (local.get $first) (local.get $n)))
        (br $next)))
    (local.get $err))

  (func (export "read") (param i32 i32) (result i32) (call $sweep (i32.const 0)))
  (func (export "all") (param i32 i32) (result i32) (call $sweep (i32.const 1)))

  ;; every 100th row through get and set
  (func (export "pct") (param i32 i32) (result i32)
    (local $rows i32) (local $row i32) (local $err i32)
    (local.set $rows (call $bind (global.get $q)))
    (block $done
      (loop $next
        (br_if $done (i32.ge_u (local.get $row) (local.get $rows)))
        (local.set $err (i32.or (local.get $err)
          (call $get (global.get $q) (local.get $row) (i32.const 1) (i32.const 65536) (i32.const 40))))
        (local.set $err (i32.or (local.get $err)
          (call $set (global.get $q) (local.get $row) (i32.const 1) (i32.const 65536) (i32.const 40))))
        (local.set $row (i32.add (local.get $row) (i32.const 100)))
        (br $next)))
    (local.get $err))
)
"#;

fn direct_wasm(c: &mut Criterion) {
    let mut group = c.benchmark_group("direct_wasm");
    group.sample_size(10);
    group.measurement_time(Duration::from_secs(4));
    for n in SIZES {
        let mut world = bench_support::world();
        let mut state = HostState::with_limits(n as u32 + 1_024, n as u32 + 1_024, u64::MAX);
        let entities = bench_support::spawn_owned(&mut world, &mut state, n, |i| {
            Transform::from_xyz(i as f32, 0.0, 0.0)
        });
        let (mut store, instance) = match bench_support::wasm_guest(DIRECT_GUEST, state) {
            Ok(g) => g,
            Err(e) => panic!("bench guest: {e:?}"),
        };
        let call = |store: &mut wasmtime::Store<HostState>, world: &mut World, name: &str| {
            match bench_support::call(store, &instance, world, name, (0, 0)) {
                Ok(code) => code,
                Err(e) => panic!("`{name}` trapped: {e:?}"),
            }
        };
        assert!(call(&mut store, &mut world, "setup") >= 0);
        for (scenario, export) in [
            (Scenario::Read, "read"),
            (Scenario::All, "all"),
            (Scenario::OnePercent, "pct"),
        ] {
            let mut round = 0.0;
            group.bench_function(BenchmarkId::new(scenario.name(), n), |b| {
                b.iter_custom(|iters| {
                    let mut total = Duration::ZERO;
                    for _ in 0..iters {
                        round += 1.0;
                        for (i, entity) in entities.iter().enumerate() {
                            if scenario.picks(i)
                                && let Some(mut t) = world.get_mut::<Transform>(*entity)
                            {
                                t.translation.y = round;
                            }
                        }
                        let start = Instant::now();
                        let code = call(&mut store, &mut world, export);
                        total += start.elapsed();
                        assert_eq!(code, 0, "{export} failed");
                    }
                    total
                });
            });
        }
    }
    group.finish();
}
