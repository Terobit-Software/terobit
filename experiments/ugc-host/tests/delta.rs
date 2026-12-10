//! Delta staging keeps each query's rows in guest memory between runs and
//! copies only rows that changed. These tests run the same script and the
//! same native perturbations with delta staging on and off, and require the
//! results to match bit for bit.
//!
//! The perturbations cover everything that can make the guest's copy stale:
//! - native writes to engine and script components, before and after the
//!   script runs;
//! - despawns, which swap other entities into freed rows, including with
//!   table lengths unchanged;
//! - spawns, which append rows;
//! - moving entities between tables;
//! - writes the host adjusts while validating (non-unit rotations).

mod common;

use bevy_app::{App, Update};
use bevy_ecs::prelude::*;
use bevy_math::Quat;
use bevy_transform::components::Transform;
use common::*;
use ugc_host::{UgcConfig, UgcScripts, UgcSet, get_script_component, insert_script_component, load_script_systems};

#[derive(Component)]
struct Marker;

/// Runs before the script: native writes, churn, and table moves.
fn perturb_before(world: &mut World, mut frame: Local<u32>) {
    *frame += 1;
    let f = *frame;
    let mut q = world.query::<(Entity, &mut Transform)>();
    let mut ents: Vec<Entity> = q.iter(world).map(|(e, _)| e).collect();
    ents.sort_by_key(|e| e.to_bits());
    for (i, &e) in ents.iter().enumerate() {
        if (i as u32 + f) % 11 == 0 {
            world.get_mut::<Transform>(e).unwrap().translation.y += 1.0;
        }
        if (i as u32 + f) % 17 == 0 {
            // Non-unit rotation: the script's write-back renormalizes it.
            world.get_mut::<Transform>(e).unwrap().rotation = Quat::from_xyzw(0.0, 0.0, 2.0, 0.0);
        }
        if (i as u32 + 2 * f) % 13 == 0 {
            let v = Vel([f as f32 * 0.01, -1.0, 0.5]);
            insert_script_component(world, e, "demo", "Vel", v).unwrap();
        }
    }
    if f % 5 == 0 {
        for &e in ents.iter().skip(f as usize % 7).step_by(97) {
            world.despawn(e);
        }
        for k in 0..20 {
            let i = (f * 100 + k) as usize;
            let e = world.spawn(transform(i)).id();
            insert_script_component(world, e, "demo", "Vel", Vel(vel(i))).unwrap();
            insert_script_component(world, e, "demo", "Health", Health(health(i))).unwrap();
        }
    }
    if f % 4 == 2 {
        // Same count out and in: table lengths (and so the staged runs) stay
        // the same, but despawns swap tail rows, with their old change ticks,
        // into the freed rows. Only the entity comparison catches that.
        for &e in ents.iter().skip(f as usize % 3).step_by(211) {
            world.despawn(e);
            let i = e.index_u32() as usize + 7;
            let n = world.spawn(transform(i)).id();
            insert_script_component(world, n, "demo", "Vel", Vel(vel(i))).unwrap();
            insert_script_component(world, n, "demo", "Health", Health(health(i))).unwrap();
            // Same components as the originals, so it lands in their table.
            insert_script_component(world, n, "demo", "Target", Target(n.to_bits())).unwrap();
        }
    }
    if f % 3 == 0 {
        for &e in ents.iter().skip(f as usize % 5).step_by(29) {
            if let Ok(mut em) = world.get_entity_mut(e) {
                if em.contains::<Marker>() {
                    em.remove::<Marker>();
                } else {
                    em.insert(Marker);
                }
            }
        }
    }
}

/// Runs after the script, so its writes land between two script runs too.
fn perturb_after(mut q: Query<(Entity, &mut Transform)>, mut frame: Local<u32>) {
    *frame += 1;
    for (e, mut t) in &mut q {
        if (e.index_u32() + *frame) % 23 == 0 {
            t.translation.x -= 0.5;
        }
    }
}

fn run(delta: bool, sys: &str, frames: usize) -> (Vec<(u64, [u32; 10])>, Vec<(u64, u32)>, u64) {
    let cfg = UgcConfig { delta_staging: delta, ..Default::default() };
    let mut app: App = script_app(cfg);
    populate_script(&mut app, 3000, "demo");
    let id = load_script_systems(app.world_mut(), "demo", demo(), Some(&[sys])).unwrap();
    app.add_systems(Update, (perturb_before.before(UgcSet), perturb_after.after(UgcSet)));
    for _ in 0..frames {
        step(&mut app);
    }
    let st = app.world().resource::<UgcScripts>().status(id);
    assert!(st.disabled.is_none(), "{st:?}");
    let w = app.world_mut();
    let mut ts: Vec<(u64, [u32; 10])> = w
        .query::<(Entity, &Transform)>()
        .iter(w)
        .map(|(e, t)| {
            let (a, r, s) = (t.translation.to_array(), t.rotation.to_array(), t.scale.to_array());
            let v = [a[0], a[1], a[2], r[0], r[1], r[2], r[3], s[0], s[1], s[2]];
            (e.to_bits(), v.map(f32::to_bits))
        })
        .collect();
    ts.sort();
    let mut hs: Vec<(u64, u32)> = ts
        .iter()
        .filter_map(|&(b, _)| {
            get_script_component::<Health>(w, Entity::from_bits(b), "demo", "Health").map(|h| (b, h.0.to_bits()))
        })
        .collect();
    hs.sort();
    (ts, hs, st.ns_pack)
}

fn check(sys: &str) {
    let (t_full, h_full, _) = run(false, sys, 60);
    let (t_delta, h_delta, _) = run(true, sys, 60);
    assert_eq!(t_full.len(), t_delta.len());
    for (a, b) in t_full.iter().zip(&t_delta) {
        assert_eq!(a, b, "{sys}: transform differs (full vs delta)");
    }
    assert_eq!(h_full, h_delta, "{sys}: health differs");
}

#[test]
fn w2_delta_matches_full_under_churn() {
    check("w2_integrate");
}

#[test]
fn w5_delta_matches_full_under_churn() {
    check("w5_health");
}

#[test]
fn w5e_delta_matches_full_under_churn() {
    check("w5e_health");
}
