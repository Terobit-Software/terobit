//! D2-only safety: raw guests that call the `ugc:ecs/data` builtin directly,
//! bypassing the SDK. On D2, writes land in Bevy's columns in place, so the
//! rules differ from B2 (DUAL_PATH.md section 3):
//! - a non-finite write traps in the builtin before it lands;
//! - a finite but invalid write lands and is repaired after the run;
//! - writes before a trap stay, and still get change ticks and repairs;
//! - any access outside a descriptor traps, and so does any store to a
//!   read-only column.

mod common;

use bevy_app::App;
use bevy_ecs::prelude::*;
use bevy_math::{Quat, Vec3};
use bevy_transform::components::Transform;
use common::*;
use ugc_host::{ScriptStatus, UgcConfig, UgcScripts, load_script};

/// A direct-path core module with one system `x` whose one query writes
/// `Transform` (slot `info(0)` is the entity column, `info(0) + 1` the
/// Transform column). `body` is the run function's body.
fn raw(body: &str) -> Vec<u8> {
    let meta = "ugc 1\nsystem x\nquery 0\n  entity\n  write e Transform 40 4\nendquery\nend\n";
    let le = |v: u32| v.to_le_bytes().iter().map(|b| format!("\\{b:02x}")).collect::<String>();
    let wat = format!(
        r#"(module
  (import "ugc:ecs/data" "rows" (func $rows (param i32) (result i32)))
  (import "ugc:ecs/data" "info" (func $info (param i32) (result i32)))
  (import "ugc:ecs/data" "get-u32" (func $get (param i32 i32 i32) (result i32)))
  (import "ugc:ecs/data" "set-u32" (func $set (param i32 i32 i32 i32)))
  (import "ugc:ecs/data" "get-row" (func $row (param i32 i32 i32)))
  (memory (export "memory") 1)
  (data (i32.const 1024) "{meta_esc}")
  (data (i32.const 64) "{ptr}{len}")
  (data (i32.const 72) "{zero}{zero}")
  (func (export "ugc-abi") (result i32) (i32.const 1))
  (func (export "ugc-out") (result i32) (i32.const 72))
  (func (export "ugc-meta-x") (result i32) (i32.const 64))
  (func (export "ugc-run-x") (param f64 f32 i32)
    (local $t i32)
    (local.set $t (i32.add (call $info (i32.const 0)) (i32.const 1)))
    {body}))"#,
        meta_esc = meta.replace('\n', "\\n"),
        ptr = le(1024),
        len = le(meta.len() as u32),
        zero = le(0),
    );
    ::wat::parse_str(wat).unwrap()
}

fn f(v: f32) -> String {
    format!("(i32.const {})", v.to_bits() as i32)
}

fn run(body: &str, frames: usize) -> (App, Vec<Entity>, Vec<Transform>, ScriptStatus) {
    let mut app = script_app(UgcConfig::default());
    let ents: Vec<Entity> = (0..10).map(|i| app.world_mut().spawn(transform(i)).id()).collect();
    let ts = (0..10).map(transform).collect();
    let id = load_script(app.world_mut(), "evil", &raw(body)).expect("load");
    for _ in 0..frames {
        step(&mut app);
    }
    let st = app.world().resource::<UgcScripts>().status(id);
    (app, ents, ts, st)
}

fn tf(app: &App, e: Entity) -> Transform {
    *app.world().get::<Transform>(e).unwrap()
}

fn untouched(app: &App, ents: &[Entity], ts: &[Transform], skip: &[usize]) {
    for (i, (&e, t)) in ents.iter().zip(ts).enumerate() {
        if !skip.contains(&i) {
            assert_eq!(tf(app, e), *t, "entity {i}");
        }
    }
}

#[test]
fn valid_write_lands_in_place() {
    // Row 0, word 0 (translation.x) = 5.
    let (app, ents, ts, st) = run(&format!("(call $set (local.get $t) (i32.const 0) (i32.const 0) {})", f(5.0)), 1);
    assert!(st.disabled.is_none(), "{st:?}");
    assert_eq!(tf(&app, ents[0]).translation.x, 5.0);
    untouched(&app, &ents, &ts, &[0]);
}

#[test]
fn nan_traps_but_earlier_writes_stay_and_are_ticked() {
    let body = format!(
        "(call $set (local.get $t) (i32.const 0) (i32.const 1) {})
         (call $set (local.get $t) (i32.const 1) (i32.const 1) {})",
        f(7.0),
        f(f32::NAN)
    );
    let (app, ents, ts, st) = run(&body, 1);
    assert!(st.disabled.as_deref().unwrap_or("").contains("unreachable"), "{st:?}");
    // The write before the trap landed (D2 has no rollback)...
    assert_eq!(tf(&app, ents[0]).translation.y, 7.0);
    // ...and was flagged changed by the run (later than the spawn tick the
    // other rows still carry); the NaN never landed.
    let last = |e: Entity| app.world().entity(e).get_ref::<Transform>().unwrap().last_changed();
    assert!(last(ents[0]).get() > last(ents[1]).get(), "{:?} vs {:?}", last(ents[0]), last(ents[1]));
    untouched(&app, &ents, &ts, &[0]);
}

#[test]
fn infinities_trap() {
    let body = format!("(call $set (local.get $t) (i32.const 2) (i32.const 7) {})", f(f32::NEG_INFINITY));
    let (app, ents, ts, st) = run(&body, 1);
    assert!(st.disabled.as_deref().unwrap_or("").contains("unreachable"), "{st:?}");
    untouched(&app, &ents, &ts, &[]);
}

#[test]
fn finite_but_invalid_writes_are_repaired() {
    // Row 3: translation.x = 1e30 (over the 1e7 bound); rotation all zero.
    let body = format!(
        "(call $set (local.get $t) (i32.const 3) (i32.const 0) {big})
         (call $set (local.get $t) (i32.const 3) (i32.const 6) {z})",
        big = f(1e30),
        z = f(0.0)
    );
    let (app, ents, ts, st) = run(&body, 2);
    assert!(st.disabled.is_none(), "{st:?}");
    assert_eq!(st.rejected_writes, 2, "one repair per run");
    let t = tf(&app, ents[3]);
    assert_eq!(t.translation.x, UgcConfig::default().max_abs_translation);
    assert_eq!(t.rotation, Quat::IDENTITY);
    assert_eq!(t.scale, Vec3::ONE);
    untouched(&app, &ents, &ts, &[3]);
}

#[test]
fn get_row_reads_the_whole_row() {
    // Read row 2 into guest memory at 128, then write its word 1
    // (translation.y) into row 0's translation.x.
    let body = "(call $row (local.get $t) (i32.const 2) (i32.const 128))
                (call $set (local.get $t) (i32.const 0) (i32.const 0) (i32.load (i32.const 132)))";
    let (app, ents, ts, st) = run(body, 1);
    assert!(st.disabled.is_none(), "{st:?}");
    assert_eq!(tf(&app, ents[0]).translation.x, ts[2].translation.y);
    untouched(&app, &ents, &ts, &[0]);
}

#[test]
fn out_of_range_rows_trap() {
    for body in [
        "(drop (call $get (local.get $t) (call $rows (local.get $t)) (i32.const 0)))",
        "(call $set (local.get $t) (i32.const 10) (i32.const 0) (i32.const 0))",
        "(drop (call $get (local.get $t) (i32.const -1) (i32.const 0)))",
        "(call $row (local.get $t) (i32.const 10) (i32.const 128))",
        // In range, but the return area runs off the guest's memory.
        "(call $row (local.get $t) (i32.const 0) (i32.const 65530))",
    ] {
        let (app, ents, ts, st) = run(body, 1);
        assert!(st.disabled.is_some(), "{body}: {st:?}");
        untouched(&app, &ents, &ts, &[]);
    }
}

#[test]
fn unused_and_masked_slots_trap() {
    for body in [
        // Slot 63 is never filled for this query: empty descriptor.
        "(drop (call $get (i32.const 63) (i32.const 0) (i32.const 0)))",
        // 1000 & 63 = 40: also empty.
        "(call $set (i32.const 1000) (i32.const 0) (i32.const 0) (i32.const 0))",
        "(call $row (i32.const 63) (i32.const 0) (i32.const 128))",
    ] {
        let (app, ents, ts, st) = run(body, 1);
        assert!(st.disabled.is_some(), "{body}: {st:?}");
        untouched(&app, &ents, &ts, &[]);
    }
}

#[test]
fn stores_to_read_only_columns_trap() {
    // The entity column (slot info(0)) is read-only.
    let (app, ents, ts, st) = run("(call $set (call $info (i32.const 0)) (i32.const 0) (i32.const 0) (i32.const 0))", 1);
    assert!(st.disabled.is_some(), "{st:?}");
    untouched(&app, &ents, &ts, &[]);
    assert!(app.world().get_entity(ents[0]).is_ok());
}

#[test]
fn field_indices_are_masked_to_initialized_words() {
    // Word 1000 & 15 = 8 (scale.y): a masked index is still a real word, so
    // it is a write, not a trap. Words 10..15 alias translation.x.
    let body = format!(
        "(call $set (local.get $t) (i32.const 4) (i32.const 1000) {})
         (call $set (local.get $t) (i32.const 5) (i32.const 13) {})",
        f(2.0),
        f(-3.0)
    );
    let (app, ents, ts, st) = run(&body, 1);
    assert!(st.disabled.is_none(), "{st:?}");
    assert_eq!(tf(&app, ents[4]).scale.y, 2.0);
    assert_eq!(tf(&app, ents[5]).translation.x, -3.0);
    untouched(&app, &ents, &ts, &[4, 5]);
}

#[test]
fn imports_outside_the_builtin_are_refused() {
    let mut app = script_app(UgcConfig::default());
    let wat = r#"(module
      (import "ugc:ecs/data" "rows" (func (param i32) (result i32)))
      (import "env" "evil" (func))
      (memory (export "memory") 1))"#;
    let e = load_script(app.world_mut(), "evil", &::wat::parse_str(wat).unwrap()).unwrap_err().to_string();
    assert!(e.contains("may import only"), "{e}");
}

#[test]
fn descriptors_are_cleared_after_every_run() {
    // Two systems can't share a store's descriptors: after a run (even a
    // trapping one) the header is empty, so a stray call would trap. Check
    // through a script that traps on frame 1, then is disabled for good.
    let (_, _, _, st) = run(&format!("(call $set (local.get $t) (i32.const 0) (i32.const 0) {})", f(f32::NAN)), 3);
    assert_eq!(st.runs, 1, "{st:?}");
}

#[test]
fn a_second_guest_memory_is_refused() {
    // The store allows two memories (guest + builtin); a guest may not take
    // the builtin's.
    let mut app = script_app(UgcConfig::default());
    let wat = r#"(module
      (import "ugc:ecs/data" "rows" (func (param i32) (result i32)))
      (memory (export "memory") 1)
      (memory 1))"#;
    let e = load_script(app.world_mut(), "evil", &::wat::parse_str(wat).unwrap()).unwrap_err().to_string();
    assert!(e.contains("at most one memory"), "{e}");
}
