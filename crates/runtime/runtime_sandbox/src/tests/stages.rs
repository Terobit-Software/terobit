//! the update stages on a real app: the physics stages once per tick of
//! `Time<Fixed>`, the render stages once per frame, and the frame info each
//! call sees. no physics plugin: the sandbox runs on the fixed clock alone

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]

use std::time::Duration;

use bevy::{
    app::App,
    time::{Fixed, Time, TimePlugin, TimeUpdateStrategy},
    transform::components::Transform,
};

use crate::{
    RuntimeSandboxPlugin,
    bench_support::{
        self, is_poisoned, load_module, module_memory,
        probe::{self, POST_PHYSICS, POST_RENDER, PRE_PHYSICS, PRE_RENDER, Record},
        with_module_state, write_module_memory,
    },
};

const STEP: Duration = Duration::from_millis(10);

/// time and the sandbox with `modules` probe guests, a 10 ms tick, and the
/// clock started
fn app(modules: usize) -> App {
    let mut app = App::new();
    app.add_plugins((TimePlugin, RuntimeSandboxPlugin));
    app.world_mut()
        .resource_mut::<Time<Fixed>>()
        .set_timestep(STEP);
    for i in 0..modules {
        load_module(
            app.world_mut(),
            &format!("probe{i}"),
            &probe::wat(0).into_bytes(),
        );
    }
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
    app.update();
    app
}

/// one frame of `delta`
fn frame(app: &mut App, delta: Duration) {
    app.insert_resource(TimeUpdateStrategy::ManualDuration(delta));
    app.update();
}

fn records(app: &mut App, module: usize) -> Vec<Record> {
    probe::records(&module_memory(app.world_mut(), module))
}

fn calls(app: &mut App, module: usize) -> [u32; 4] {
    probe::calls(&module_memory(app.world_mut(), module))
}

/// the records logged since `from`, without post-render, which belongs to the
/// frame before
fn frame_records(app: &mut App, from: usize) -> Vec<Record> {
    records(app, 0)
        .into_iter()
        .skip(from)
        .filter(|r| r.stage != POST_RENDER)
        .collect()
}

fn stages(records: &[Record]) -> Vec<u32> {
    records.iter().map(|r| r.stage).collect()
}

#[test]
fn the_physics_stages_run_once_per_tick() {
    let mut app = app(1);
    let [pre, post, render, _] = calls(&mut app, 0);
    assert_eq!((pre, post), (0, 0));
    for (delta, ticks) in [
        (Duration::from_millis(5), 0),
        (Duration::from_millis(5), 1),
        (Duration::from_millis(10), 1),
        (Duration::from_millis(40), 4),
        (Duration::from_millis(2), 0),
        (Duration::from_millis(25), 2),
    ] {
        let from = records(&mut app, 0).len();
        let before = calls(&mut app, 0);
        frame(&mut app, delta);
        let after = calls(&mut app, 0);
        assert_eq!(after[0] - before[0], ticks, "pre-physics for {delta:?}");
        assert_eq!(after[1] - before[1], ticks, "post-physics for {delta:?}");
        assert_eq!(after[2] - before[2], 1, "pre-render once a frame");
        assert_eq!(after[3] - before[3], 1, "post-render once a frame");
        // pre, post for each tick, then pre-render
        let mut expected = Vec::new();
        for _ in 0..ticks {
            expected.extend([PRE_PHYSICS, POST_PHYSICS]);
        }
        expected.push(PRE_RENDER);
        assert_eq!(
            stages(&frame_records(&mut app, from)),
            expected,
            "{delta:?}"
        );
    }
    assert_eq!(render, 1);
}

#[test]
fn frame_info_holds_the_tick_and_frame_fields() {
    let mut app = app(1);
    let mut last_tick = 0;
    for (n, delta) in [5u64, 5, 40, 13, 0, 31].into_iter().enumerate() {
        let from = records(&mut app, 0).len();
        frame(&mut app, Duration::from_millis(delta));
        let frame_records = frame_records(&mut app, from);
        let physics: Vec<_> = frame_records
            .iter()
            .filter(|r| matches!(r.stage, PRE_PHYSICS | POST_PHYSICS))
            .collect();
        let ticks = physics.len() as u32 / 2;
        let render = frame_records.last().unwrap();
        assert_eq!(render.stage, PRE_RENDER);
        for record in &frame_records {
            // the frame fields are the same for every call of the frame, and
            // say how many ticks it runs before the first one runs
            assert_eq!(record.info.ticks_this_frame, ticks, "frame {n}");
            assert_eq!(record.info.frame, n as u64 + 1, "frame {n}");
            assert_eq!(record.info.delta_secs, delta as f64 / 1000.0);
            assert_eq!(record.info.fixed_delta_secs, STEP.as_secs_f64());
        }
        // physics stages: the tick being run, the same for pre and post
        for (i, pair) in physics.chunks(2).enumerate() {
            let tick = last_tick + i as u64 + 1;
            assert_eq!(pair[0].info.tick, tick);
            assert_eq!(pair[1].info.tick, tick);
        }
        last_tick += u64::from(ticks);
        // render: the last completed tick, and where the frame is drawn
        assert_eq!(render.info.tick, last_tick);
        let fraction = app.world().resource::<Time<Fixed>>().overstep_fraction();
        assert_eq!(render.info.overstep_fraction, fraction, "frame {n}");
    }
}

#[test]
fn post_render_sees_the_frame_it_finishes() {
    let mut app = app(1);
    frame(&mut app, Duration::from_millis(30));
    let from = records(&mut app, 0).len();
    frame(&mut app, Duration::from_millis(5));
    let all = records(&mut app, 0);
    let post_render = all[from];
    assert_eq!(post_render.stage, POST_RENDER);
    let pre_render = all[from - 1];
    assert_eq!(pre_render.stage, PRE_RENDER);
    assert_eq!(post_render.info, pre_render.info);
}

#[test]
fn a_tick_rate_change_and_a_stall_are_reported() {
    let mut app = app(1);
    frame(&mut app, Duration::from_millis(20));
    // a new rate applies from the next frame's ticks
    app.world_mut()
        .resource_mut::<Time<Fixed>>()
        .set_timestep(Duration::from_millis(25));
    let from = records(&mut app, 0).len();
    frame(&mut app, Duration::from_millis(50));
    let recs = frame_records(&mut app, from);
    assert_eq!(recs.len(), 2 * 2 + 1);
    for record in &recs {
        assert_eq!(record.info.fixed_delta_secs, 0.025);
        assert_eq!(record.info.ticks_this_frame, 2);
    }

    // a stall: Bevy's own max delta (250 ms, no physics cap here) limits the
    // frame, and ticks_this_frame is what really runs
    let from = records(&mut app, 0).len();
    frame(&mut app, Duration::from_secs(3));
    let recs = frame_records(&mut app, from);
    let ticks = recs.iter().filter(|r| r.stage == PRE_PHYSICS).count() as u32;
    assert_eq!(ticks, 10);
    assert!(recs.iter().all(|r| r.info.ticks_this_frame == ticks));
}

#[test]
fn a_module_poisoned_in_pre_physics_isnt_called_again_that_frame() {
    let mut app = app(2);
    frame(&mut app, Duration::from_millis(10));
    assert!(write_module_memory(
        app.world_mut(),
        0,
        probe::TRAP_PRE_AT,
        &1u32.to_le_bytes()
    ));
    let before = calls(&mut app, 0);
    frame(&mut app, Duration::from_millis(40));
    assert_eq!(is_poisoned(app.world(), 0), Some(true));
    // post-render (for the frame before) ran first. then it trapped in the
    // first tick's pre-physics before counting, and nothing ran after it: not
    // that tick's post-physics, the three ticks after it, or pre-render
    let mut expected = before;
    expected[3] += 1;
    assert_eq!(calls(&mut app, 0), expected);
    // the other module ran all four ticks
    assert_eq!(is_poisoned(app.world(), 1), Some(false));
    let other = calls(&mut app, 1);
    assert_eq!(other[0], 5);
    assert_eq!(other[1], 5);
    frame(&mut app, Duration::from_millis(40));
    assert_eq!(calls(&mut app, 0), expected);
}

#[test]
fn despawn_notices_are_delivered_once_not_per_tick() {
    let mut app = app(1);
    let entities = with_module_state(app.world_mut(), 0, |world, state| {
        bench_support::spawn_owned(world, state, 3, |_| Transform::default())
    })
    .unwrap();
    for entity in &entities {
        app.world_mut().despawn(*entity);
    }
    let from = records(&mut app, 0).len();
    frame(&mut app, Duration::from_millis(40));
    let recs = records(&mut app, 0)[from..].to_vec();
    // post-render comes first in the frame and takes them
    assert_eq!(recs[0].stage, POST_RENDER);
    assert_eq!(recs[0].notices, 3);
    assert!(recs[1..].iter().all(|r| r.notices == 0), "{recs:?}");
    assert_eq!(
        stages(&recs[1..])
            .iter()
            .filter(|&&s| s == PRE_PHYSICS)
            .count(),
        4
    );

    // a despawn between frames reaches the first tick's pre-physics, once
    let more = with_module_state(app.world_mut(), 0, |world, state| {
        bench_support::spawn_owned(world, state, 2, |_| Transform::default())
    })
    .unwrap();
    frame(&mut app, Duration::from_millis(1));
    for entity in &more {
        app.world_mut().despawn(*entity);
    }
    // a module despawning mid-frame would be seen by the next stage; here
    // the host does it before the frame, and post-render is first again
    let from = records(&mut app, 0).len();
    frame(&mut app, Duration::from_millis(40));
    let recs = records(&mut app, 0)[from..].to_vec();
    let total: u32 = recs.iter().map(|r| r.notices).sum();
    assert_eq!(total, 2);
}

#[test]
fn without_a_fixed_clock_the_render_stages_still_run() {
    // the loader tests' setup: no TimePlugin, so no fixed loop at all
    let mut app = App::new();
    app.add_plugins(RuntimeSandboxPlugin);
    app.insert_resource(Time::<()>::default());
    load_module(app.world_mut(), "probe", &probe::wat(0).into_bytes());
    app.update();
    app.update();
    let [pre, post, pre_render, _] = calls(&mut app, 0);
    assert_eq!((pre, post), (0, 0));
    assert_eq!(pre_render, 2);
    let render = *records(&mut app, 0).last().unwrap();
    assert_eq!(render.info.ticks_this_frame, 0);
    assert_eq!(render.info.tick, 0);
}
