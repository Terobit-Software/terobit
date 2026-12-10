//! Phase 5 safety gate: hostile guests must not crash the host, corrupt the
//! world, or affect other scripts. Each refused action is counted.

mod common;

use std::time::Instant;

use bevy_app::App;
use bevy_ecs::prelude::*;
use bevy_transform::components::Transform;
use common::wat::Guest;
use common::*;
use ugc_host::{ScriptId, ScriptStatus, UgcConfig, UgcScripts, load_script, load_script_systems};

fn host_world(n: usize) -> (App, Vec<Entity>, Vec<Transform>) {
    let mut app = script_app(UgcConfig::default());
    let ents: Vec<Entity> = (0..n).map(|i| app.world_mut().spawn(transform(i)).id()).collect();
    let ts = (0..n).map(transform).collect();
    (app, ents, ts)
}

fn status(app: &App, id: ScriptId) -> ScriptStatus {
    app.world().resource::<UgcScripts>().status(id)
}

fn assert_untouched(app: &App, ents: &[Entity], ts: &[Transform]) {
    for (i, (&e, t)) in ents.iter().zip(ts).enumerate() {
        assert_eq!(app.world().get::<Transform>(e), Some(t), "entity {i} was modified or removed");
    }
}

fn assert_sane(app: &App, ents: &[Entity]) {
    for &e in ents {
        let t = app.world().get::<Transform>(e).expect("entity still has its Transform");
        assert!(t.translation.is_finite() && t.scale.is_finite() && t.rotation.is_finite(), "{t:?}");
        assert!((t.rotation.length() - 1.0).abs() < 1e-3, "{t:?}");
    }
}

fn load_err(g: Guest) -> String {
    let (mut app, ..) = host_world(1);
    let t = Instant::now();
    let r = load_script(app.world_mut(), "evil", &g.bytes());
    assert!(t.elapsed().as_secs_f32() < 2.0, "load took {:?}", t.elapsed());
    format!("{:#}", r.expect_err("load should fail"))
}

/// Load a raw guest, run some frames, return the app and its status.
fn run_raw(g: Guest, frames: usize) -> (App, Vec<Entity>, Vec<Transform>, ScriptStatus) {
    let (mut app, ents, ts) = host_world(100);
    let id = load_script(app.world_mut(), "evil", &g.bytes()).expect("load");
    for _ in 0..frames {
        step(&mut app);
    }
    let st = status(&app, id);
    (app, ents, ts, st)
}

// ----------------------------------------------------------------- loading

#[test]
fn imports_are_refused() {
    let e = load_err(Guest { imports: r#"(import "env" "host_fn" (func))"#.into(), ..Default::default() });
    assert!(e.contains("may not import"), "{e}");
}

#[test]
fn memory64_is_refused() {
    let src = r#"(module (memory (export "memory") i64 1))"#;
    let (mut app, ..) = host_world(1);
    assert!(load_script(app.world_mut(), "evil", &::wat::parse_str(src).unwrap()).is_err());
}

#[test]
fn metadata_out_of_bounds_is_refused() {
    let e = load_err(Guest { meta_body: Some("(i64.const 0xfffffff000000010)".into()), ..Default::default() });
    assert!(e.contains("out of bounds"), "{e}");
    let e = load_err(Guest { meta_body: Some("(i64.const 0x0000040000ffffff)".into()), ..Default::default() });
    assert!(e.contains("too large"), "{e}");
}

#[test]
fn garbage_metadata_is_refused() {
    for m in [
        "hello",
        "ugc 2\nsystem s\nend",
        "ugc 1\nsystem other\nend",
        "ugc 1\nsystem s\nquery 0\n  write e Transform 40 4\n",
        "ugc 1\nsystem s\nquery 0\n  write e Transform 99999999999 4\nendquery\nend",
        "ugc 1\nsystem s\nquery 0\n  write e Transform 40 3\nendquery\nend",
        "ugc 1\nsystem s\nquery 0\n  write x Transform 40 4\nendquery\nend",
        "ugc 1\nsystem s\nquery 0\n  write s ../../etc 4 4\nendquery\nend",
        "ugc 1\nsystem s\nres time\nres time\nend",
        "ugc 1\nsystem s\nmsgw M 0 1\nend",
    ] {
        load_err(Guest { meta: m.into(), ..Default::default() });
    }
}

#[test]
fn bad_component_declarations_are_refused() {
    let e = load_err(Guest {
        meta: "ugc 1\nsystem s\nquery 0\n  write e Transform 12 4\nendquery\nend".into(),
        ..Default::default()
    });
    assert!(e.contains("engine component Transform"), "{e}");
    let e = load_err(Guest { meta: "ugc 1\nsystem s\nquery 0\n  read e GlobalTransform 48 4\nendquery\nend".into(), ..Default::default() });
    assert!(e.contains("no engine component"), "{e}");
    let e = load_err(Guest {
        meta: "ugc 1\nsystem s\nquery 0\n  write e Transform 40 4\nendquery\nquery 1\n  read e Transform 40 4\nendquery\nend".into(),
        ..Default::default()
    });
    assert!(e.contains("conflict"), "{e}");
}

#[test]
fn infinite_loop_at_load_is_interrupted() {
    load_err(Guest { meta_body: Some("(loop (br 0)) (i64.const 0)".into()), ..Default::default() });
    load_err(Guest { start: "(start $st)".into(), extra: "(func $st (loop (br 0)))".into(), ..Default::default() });
}

// ----------------------------------------------------------------- running

#[test]
fn prepare_refusal_and_bad_tables_disable_the_script() {
    for prep in [
        "(i32.const 0)",
        "(i32.const 0xfffffff0)",
        // rows not written: table says 0 rows
        "(i32.const 4096)",
        // column pointer far out of bounds
        "(i32.store (i32.const 4096) (local.get 1)) (i32.store (i32.const 4108) (i32.const 0x7fffffff)) (i32.const 4096)",
        // dirty pointer out of bounds
        "(i32.store (i32.const 4096) (local.get 1)) (i32.store (i32.const 4112) (i32.const 0x1ffff)) (i32.const 4096)",
    ] {
        let (app, ents, ts, st) = run_raw(Guest { prepare: prep.into(), ..Default::default() }, 3);
        assert!(st.disabled.as_deref().unwrap_or("").contains("ABI"), "{prep}: {st:?}");
        assert_eq!(st.runs, 1, "disabled after the first run");
        assert_untouched(&app, &ents, &ts);
    }
}

#[test]
fn overlapping_columns_and_garbage_writes_are_validated() {
    // Entities, data and dirty all alias the same bytes; the guest fills
    // them with 0xff (NaN) or 1.0f.
    for fill in ["0xff", "0x3f"] {
        let g = Guest {
            prepare: "(i32.store (i32.const 4096) (local.get 1)) (i32.store (i32.const 4100) (i32.const 16384)) \
                      (i32.store (i32.const 4112) (i32.const 16384)) (i32.const 4096)"
                .into(),
            run: format!("(memory.fill (i32.const 16384) (i32.const {fill}) (i32.const 8000))"),
            ..Default::default()
        };
        let (app, ents, ts, st) = run_raw(g, 3);
        assert!(st.disabled.is_none(), "{st:?}");
        assert_sane(&app, &ents);
        if fill == "0xff" {
            assert_untouched(&app, &ents, &ts);
            assert_eq!(st.rejected_writes, 300, "{st:?}");
        }
    }
}

#[test]
fn bad_globals_or_out_pointers_disable_the_script() {
    for g in [
        Guest { globals: "(i32.const 0xffffffff)".into(), ..Default::default() },
        Guest { out: "(i32.const 0x7ffffffc)".into(), ..Default::default() },
        // out says [ptr far away, len 16]
        Guest {
            out: "(i32.store (i32.const 128) (i32.const 0x7fff0000)) (i32.store (i32.const 132) (i32.const 16)) (i32.const 128)".into(),
            ..Default::default()
        },
    ] {
        let (app, ents, ts, st) = run_raw(g, 2);
        assert!(st.disabled.is_some(), "{st:?}");
        assert_untouched(&app, &ents, &ts);
    }
}

#[test]
fn oversized_or_corrupt_command_streams_are_dropped() {
    // len over the cap: refused, not applied, script keeps running.
    let g = Guest {
        out: "(i32.store (i32.const 128) (i32.const 0)) (i32.store (i32.const 132) (i32.const 0x7fffffff)) (i32.const 128)".into(),
        ..Default::default()
    };
    let (_, _, _, st) = run_raw(g, 2);
    assert!(st.disabled.is_none() && st.rejected_cmds == 2, "{st:?}");
    // A valid despawn followed by garbage: nothing applied.
    let g = Guest {
        out: "(i32.store (i32.const 128) (i32.const 20000)) (i32.store (i32.const 132) (i32.const 12)) (i32.const 128)".into(),
        extra: r#"(data (i32.const 20000) "\02\00\00\00\00\01\00\00\00\ff\ff\ff")"#.into(),
        ..Default::default()
    };
    let (app, ents, ts, st) = run_raw(g, 2);
    assert!(st.disabled.is_none() && st.rejected_cmds == 2, "{st:?}");
    assert_untouched(&app, &ents, &ts);
}

#[test]
fn memory_growth_is_capped() {
    // Grow one page at a time until refused; then trap if we got past the cap.
    let g = Guest {
        run: "(block $done (loop $l (br_if $done (i32.eq (memory.grow (i32.const 1)) (i32.const -1))) (br $l))) \
              (if (i32.gt_u (memory.size) (i32.const 512)) (then unreachable))"
            .into(),
        ..Default::default()
    };
    let (app, ents, _, st) = run_raw(g, 2);
    assert!(st.disabled.is_none(), "grow past {} MiB: {st:?}", UgcConfig::default().max_memory_bytes >> 20);
    assert_sane(&app, &ents);
}

// ----------------------------------------------------------- SDK hostiles

fn run_sdk(sys: &str, frames: usize) -> (App, Vec<Entity>, Vec<Transform>, ScriptStatus, f32) {
    let (mut app, ents, ts) = host_world(300);
    let id = load_script_systems(app.world_mut(), "evil", hostile(), Some(&[sys])).unwrap();
    let t = Instant::now();
    for _ in 0..frames {
        step(&mut app);
    }
    let secs = t.elapsed().as_secs_f32();
    let st = status(&app, id);
    (app, ents, ts, st, secs)
}

#[test]
fn nan_and_degenerate_transforms_are_rejected() {
    let (app, ents, ts, st, _) = run_sdk("nan_writer", 3);
    if direct() {
        // D2: the first write is a NaN, and the builtin traps on it before
        // it lands. (Partial writes before a trap: tests/direct.rs.)
        assert!(st.disabled.as_deref().unwrap_or("").contains("unreachable"), "{st:?}");
        assert_untouched(&app, &ents, &ts);
        return;
    }
    assert!(st.disabled.is_none(), "{st:?}");
    assert_eq!(st.rejected_writes, 900);
    assert_untouched(&app, &ents, &ts);
}

#[test]
fn foreign_entities_cannot_be_despawned_or_rewritten() {
    let (app, ents, ts, st, _) = run_sdk("despawn_all", 3);
    assert!(st.disabled.is_none(), "{st:?}");
    assert_eq!(st.rejected_cmds, 3 * 300 * 3);
    assert_untouched(&app, &ents, &ts);
}

#[test]
fn forged_handles_are_harmless() {
    let (mut app, ents, ts, st, _) = run_sdk("forge", 5);
    assert!(st.disabled.is_none(), "{st:?}");
    assert_untouched(&app, &ents, &ts);
    let w = app.world_mut();
    assert_eq!(w.query::<&Transform>().iter(w).count(), 300);
}

#[test]
fn spawn_spam_is_capped() {
    let cfg = UgcConfig::default();
    let (mut app, ents, ts, st, _) = run_sdk("spawn_spam", 4);
    assert!(st.disabled.is_none(), "{st:?}");
    assert_untouched(&app, &ents, &ts);
    let w = app.world_mut();
    let owned = w.query::<&ugc_host::ScriptOwned>().iter(w).count();
    assert!(owned <= cfg.max_spawned_per_script, "{owned}");
    assert_eq!(owned, st.spawned_alive);
    // 4096 commands per run x 3 runs, then the live cap.
    assert_eq!(owned, cfg.max_spawned_per_script);
    assert!(st.rejected_cmds > 0);
}

#[test]
fn infinite_loop_is_interrupted_and_others_keep_running() {
    let (mut app, ents, ts) = host_world(100);
    for (i, &e) in ents.iter().enumerate() {
        ugc_host::insert_script_component(app.world_mut(), e, "demo", "Vel", Vel(vel(i))).unwrap();
    }
    let bad = load_script_systems(app.world_mut(), "evil", hostile(), Some(&["spin"])).unwrap();
    let good = load_script_systems(app.world_mut(), "demo", demo(), Some(&["w2_integrate"])).unwrap();
    let t = Instant::now();
    for _ in 0..5 {
        step(&mut app);
    }
    let secs = t.elapsed().as_secs_f32();
    let (b, g) = (status(&app, bad), status(&app, good));
    assert!(b.disabled.as_deref().unwrap_or("").contains("interrupt"), "{b:?}");
    assert_eq!(b.runs, 1);
    assert!(g.disabled.is_none() && g.runs == 5, "{g:?}");
    assert!(secs < 1.0, "5 frames took {secs}s");
    // The good script moved everything.
    for (i, (&e, t0)) in ents.iter().zip(&ts).enumerate() {
        assert_ne!(app.world().get::<Transform>(e).unwrap().translation, t0.translation, "{i}");
    }
}

#[test]
fn shadow_stack_overflow_traps() {
    // Rust puts its 64 KiB shadow stack first in linear memory, so running
    // off it walks below address 0 and traps as an out-of-bounds access.
    let (app, ents, ts, st, _) = run_sdk("recurse", 2);
    assert!(st.disabled.as_deref().unwrap_or("").contains("out of bounds"), "{st:?}");
    assert_untouched(&app, &ents, &ts);
}

#[test]
fn wasm_stack_overflow_traps() {
    // Recursion that only uses the engine's stack (`max_wasm_stack`).
    let g = Guest { run: "(call $rec (i64.const 0))".into(), extra: "(func $rec (param i64) (call $rec (i64.add (local.get 0) (i64.const 1))))".into(), ..Default::default() };
    let (app, ents, ts, st) = run_raw(g, 2);
    assert!(st.disabled.as_deref().unwrap_or("").contains("call stack exhausted"), "{st:?}");
    assert_untouched(&app, &ents, &ts);
}

#[test]
fn memory_bomb_traps() {
    let (app, ents, ts, st, secs) = run_sdk("mem_bomb", 2);
    assert!(st.disabled.is_some(), "{st:?}");
    assert!(secs < 2.0);
    assert_untouched(&app, &ents, &ts);
}

#[test]
fn panic_traps() {
    let (app, ents, ts, st, _) = run_sdk("boom", 2);
    assert!(st.disabled.as_deref().unwrap_or("").contains("unreachable"), "{st:?}");
    assert_untouched(&app, &ents, &ts);
}
