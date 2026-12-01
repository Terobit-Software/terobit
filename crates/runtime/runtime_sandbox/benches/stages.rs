//! A whole frame of module stages, with 1 and with 4 physics ticks, for a
//! module that does a fixed amount of work in each physics stage. The
//! difference between the two, divided by 3, is what one tick costs: two
//! stage calls with their notice delivery, pool top-up, mirror sync,
//! frame info write and command apply, plus the guest's work.
//!
//! Each frame also runs pre-render and post-render once. No physics plugin:
//! the physics step itself is `runtime_physics`'s spike.
//!
//! `cargo bench -p runtime_sandbox --bench stages`

#![allow(
    missing_docs,
    reason = "criterion_main! generates an undocumented main"
)]
#![allow(clippy::print_stderr, reason = "a bench reports progress on stderr")]
#![allow(clippy::panic, reason = "a bench aborts on a broken fixture")]

use std::time::Duration;

use bevy::{
    app::App,
    time::{Fixed, Time, TimePlugin, TimeUpdateStrategy},
};
use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use runtime_sandbox::{
    RuntimeSandboxPlugin,
    bench_support::{load_module, module_memory, probe},
};

const STEP: Duration = Duration::from_millis(10);

/// loop iterations each physics stage runs: none, and about a microsecond's
/// worth and a hundred
const WORK: [u32; 3] = [0, 1_000, 100_000];

fn app(work: u32) -> App {
    let mut app = App::new();
    app.add_plugins((TimePlugin, RuntimeSandboxPlugin));
    app.world_mut()
        .resource_mut::<Time<Fixed>>()
        .set_timestep(STEP);
    load_module(app.world_mut(), "probe", &probe::wat(work).into_bytes());
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
    app.update();
    app
}

fn stages(c: &mut Criterion) {
    let mut group = c.benchmark_group("frame");
    for work in WORK {
        for ticks in [1u32, 4] {
            let mut app = app(work);
            app.insert_resource(TimeUpdateStrategy::ManualDuration(STEP * ticks));
            let before = probe::calls(&module_memory(app.world_mut(), 0))[0];
            group.bench_with_input(
                BenchmarkId::new(format!("work {work}"), format!("{ticks} ticks")),
                &ticks,
                |b, _| b.iter(|| app.update()),
            );
            // every frame really ran `ticks` ticks
            let memory = module_memory(app.world_mut(), 0);
            let [pre, post, render, _] = probe::calls(&memory);
            assert_eq!(pre, post);
            assert_eq!(
                u64::from(pre - before),
                u64::from(render - 1) * u64::from(ticks)
            );
        }
    }
    group.finish();
}

criterion_group!(benches, stages);
criterion_main!(benches);
