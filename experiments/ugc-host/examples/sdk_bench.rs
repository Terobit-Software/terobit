//! SDK-path benchmark: the demo script's systems through the real plugin
//! (dynamic `FilteredEntityMut` queries, per-entity staging, validation)
//! versus the same systems written natively, each timed as a whole
//! `App::update()`. Run with:
//!   cargo run --release -p ugc-host --example sdk_bench -- [frames]
//! Set `UGC_TEST_BACKEND=direct` to run the D2 (zero-copy) build of the guest.

#[path = "../tests/common/mod.rs"]
mod common;

use std::time::Instant;

use bevy_app::{App, Update};
use bevy_ecs::prelude::*;
use bevy_time::Time;
use bevy_transform::components::Transform;
use common::*;
use ugc_host::{UgcConfig, UgcScripts, load_script_systems};

fn n_w2(time: Res<Time>, mut q: Query<(&Vel, &mut Transform)>) {
    let dt = time.delta_secs();
    for (v, mut t) in &mut q {
        t.translation.x += v.0[0] * dt;
        t.translation.y += v.0[1] * dt;
        t.translation.z += v.0[2] * dt;
    }
}

fn n_w1(q: Query<&Transform>, mut acc: Local<f32>) {
    let mut s = 0.0;
    for t in &q {
        s += t.translation.x + t.translation.y + t.translation.z;
    }
    *acc += s;
}

fn n_w3(time: Res<Time>, mut frame: Local<u32>, mut q: Query<&mut Transform>) {
    *frame += 1;
    let k = (*frame % 100) as usize;
    let dt = time.delta_secs();
    for (i, mut t) in q.iter_mut().enumerate() {
        if i % 100 == k && t.translation.y > -1.0e9 {
            t.translation.x += dt;
        }
    }
}

fn n_w5(time: Res<Time>, mut q: Query<(&Vel, &mut Transform, &mut Health)>) {
    let dt = time.delta_secs();
    for (v, mut t, mut h) in &mut q {
        t.translation.x += v.0[0] * dt;
        t.translation.y += v.0[1] * dt;
        t.translation.z += v.0[2] * dt;
        let n = h.0 - dt;
        h.0 = if n < 0.0 { 100.0 } else { n };
    }
}

fn time_frames(app: &mut App, frames: usize) -> (f64, f64) {
    for _ in 0..20 {
        step(app);
    }
    let mut v: Vec<f64> = (0..frames)
        .map(|_| {
            let t = Instant::now();
            step(app);
            t.elapsed().as_secs_f64() * 1e6
        })
        .collect();
    v.sort_by(f64::total_cmp);
    (v[v.len() / 2], v[v.len() * 95 / 100])
}

fn main() {
    let frames: usize = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(200);
    println!("| workload | N | native median µs | script median µs | script p95 µs | ratio (median) | collect | pack | guest | write-back | cmds (mean µs/run) |");
    println!("|---|---|---|---|---|---|---|---|---|---|---|");
    for &n in &[10_000usize, 100_000] {
        type Sys = fn(&mut App);
        let cases: [(&str, &str, Sys); 5] = [
            ("W1 read-only scan", "w1_sum", |a| {
                a.add_systems(Update, n_w1);
            }),
            ("W2 dense integrate", "w2_integrate", |a| {
                a.add_systems(Update, n_w2);
            }),
            ("W3 sparse 1% writes", "w3_sparse", |a| {
                a.add_systems(Update, n_w3);
            }),
            ("W5 B2 (script component)", "w5_health", |a| {
                a.add_systems(Update, n_w5);
            }),
            ("W5 E (guest-memory map)", "w5e_health", |a| {
                a.add_systems(Update, n_w5);
            }),
        ];
        for (label, sys, add_native) in cases {
            let mut nat = native_app();
            populate_native(&mut nat, n);
            add_native(&mut nat);
            let (nm, _) = time_frames(&mut nat, frames);
            let mut s = script_app(UgcConfig { table_staging: std::env::var("UGC_TABLE_STAGING").as_deref() != Ok("0"), delta_staging: std::env::var("UGC_DELTA").as_deref() != Ok("0"), run_budget_ticks: 200, ..Default::default() });
            populate_script(&mut s, n, "demo");
            let id = load_script_systems(s.world_mut(), "demo", demo(), Some(&[sys])).unwrap();
            let (sm, sp) = time_frames(&mut s, frames);
            let st = s.world().resource::<UgcScripts>().status(id);
            assert!(st.disabled.is_none(), "{st:?}");
            let r = st.runs as f64 * 1e3;
            println!(
                "| {label} | {n} | {nm:.0} | {sm:.0} | {sp:.0} | {:.1}x | {:.0} | {:.0} | {:.0} | {:.0} | {:.0} |",
                sm / nm,
                st.ns_collect as f64 / r,
                st.ns_pack as f64 / r,
                st.ns_guest as f64 / r,
                st.ns_writeback as f64 / r,
                st.ns_commands as f64 / r
            );
        }
    }
}
