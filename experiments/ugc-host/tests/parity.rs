//! The demo script's systems must produce exactly what the same systems
//! written natively in Bevy produce (bit for bit), and change detection must
//! only flag rows the script actually wrote.

mod common;

use bevy_app::Update;
use bevy_ecs::prelude::*;
use bevy_time::Time;
use bevy_transform::components::Transform;
use common::*;
use ugc_host::{UgcConfig, UgcScripts, get_script_component, load_script_systems};

fn n_w2(time: Res<Time>, mut q: Query<(&Vel, &mut Transform)>) {
    let dt = time.delta_secs();
    for (v, mut t) in &mut q {
        t.translation.x += v.0[0] * dt;
        t.translation.y += v.0[1] * dt;
        t.translation.z += v.0[2] * dt;
    }
}

fn n_w3(time: Res<Time>, frame: Local<u32>, mut q: Query<&mut Transform>) {
    let _ = frame;
    let _ = time;
    let _ = &mut q;
}

fn n_w4(time: Res<Time>, targets: Query<(Entity, &Target)>, mut pos: Query<&mut Transform>) {
    let dt = time.delta_secs();
    for (e, t) in &targets {
        let Ok(tp) = pos.get(Entity::from_bits(t.0)).map(|t| t.translation) else { continue };
        if let Ok(mut me) = pos.get_mut(e) {
            let p = me.translation;
            me.translation = p + (tp - p) * (dt * 0.1);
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

fn transforms(app: &mut bevy_app::App, ents: &[Entity]) -> Vec<Transform> {
    ents.iter().map(|&e| *app.world().get::<Transform>(e).unwrap()).collect()
}

fn same_bits(a: &[Transform], b: &[Transform]) {
    assert_eq!(a.len(), b.len());
    for (i, (x, y)) in a.iter().zip(b).enumerate() {
        let bits = |t: &Transform| (t.translation.to_array().map(f32::to_bits), t.scale.to_array().map(f32::to_bits));
        assert_eq!(bits(x), bits(y), "entity {i}: script {x:?} vs native {y:?}");
    }
}

#[derive(Component)]
struct Marker;

fn parity<M>(sys: &str, native: impl IntoScheduleConfigs<bevy_ecs::system::ScheduleSystem, M>, frames: usize, check_health: bool) {
    parity_with(UgcConfig::default(), false, sys, native, frames, check_health)
}

/// `fragment`: split entities over two tables and punch holes with despawns,
/// so table runs are short and interleaved.
fn parity_with<M>(
    cfg: UgcConfig,
    fragment: bool,
    sys: &str,
    native: impl IntoScheduleConfigs<bevy_ecs::system::ScheduleSystem, M>,
    frames: usize,
    check_health: bool,
) {
    const N: usize = 2000;
    let mut s = script_app(cfg);
    let mut se = populate_script(&mut s, N, "demo");
    let mut n = native_app();
    let mut ne = populate_native(&mut n, N);
    if fragment {
        for i in (0..N).rev() {
            if i % 7 == 0 {
                s.world_mut().despawn(se[i]);
                n.world_mut().despawn(ne[i]);
                se.remove(i);
                ne.remove(i);
            } else if i % 3 == 0 {
                s.world_mut().entity_mut(se[i]).insert(Marker);
                n.world_mut().entity_mut(ne[i]).insert(Marker);
            }
        }
    }
    let id = load_script_systems(s.world_mut(), "demo", DEMO, Some(&[sys])).unwrap();
    n.add_systems(Update, native);
    for _ in 0..frames {
        step(&mut s);
        step(&mut n);
    }
    let st = s.world().resource::<UgcScripts>().status(id);
    assert!(st.disabled.is_none(), "{st:?}");
    assert_eq!(st.runs, frames as u64);
    assert_eq!(st.rejected_writes, 0);
    same_bits(&transforms(&mut s, &se), &transforms(&mut n, &ne));
    if check_health {
        for (i, (&a, &b)) in se.iter().zip(&ne).enumerate() {
            let h: Health = get_script_component(s.world(), a, "demo", "Health").unwrap();
            assert_eq!(h.0.to_bits(), n.world().get::<Health>(b).unwrap().0.to_bits(), "health {i}");
        }
    }
}

#[test]
fn w2_matches_native() {
    parity("w2_integrate", n_w2, 30, false);
}

#[test]
fn w5_matches_native_across_tables() {
    parity_with(UgcConfig::default(), true, "w5_health", n_w5, 60, true);
}

/// W4 is order-dependent (each update reads targets earlier rows already
/// moved), and Bevy's table order across archetypes differs between two
/// worlds with different histories, so across tables it can't be compared
/// with a separate native world. Instead: the table path must match the
/// per-entity path exactly on the same fragmented world.
#[test]
fn w4_table_path_matches_per_entity_path_across_tables() {
    let run = |table_staging: bool| {
        let mut s = script_app(UgcConfig { table_staging, ..Default::default() });
        let mut se = populate_script(&mut s, 2000, "demo");
        for i in (0..2000).rev() {
            if i % 7 == 0 {
                s.world_mut().despawn(se[i]);
                se.remove(i);
            } else if i % 3 == 0 {
                s.world_mut().entity_mut(se[i]).insert(Marker);
            }
        }
        load_script_systems(s.world_mut(), "demo", DEMO, Some(&["w4_chase"])).unwrap();
        for _ in 0..30 {
            step(&mut s);
        }
        transforms(&mut s, &se)
    };
    same_bits(&run(true), &run(false));
}

#[test]
fn w5_matches_native_per_entity_path() {
    let cfg = UgcConfig { table_staging: false, ..Default::default() };
    parity_with(cfg.clone(), false, "w5_health", n_w5, 60, true);
    parity_with(cfg, true, "w5_health", n_w5, 60, true);
}

#[test]
fn w4_matches_native() {
    parity("w4_chase", n_w4, 30, false);
}

#[test]
fn w5_matches_native() {
    parity("w5_health", n_w5, 120, true);
}

#[test]
fn w5e_matches_native_transforms() {
    parity("w5e_health", n_w2, 30, false);
}

#[test]
fn w3_writes_back_only_dirty_rows() {
    let _ = n_w3;
    const N: usize = 1000;
    let mut s = script_app(UgcConfig::default());
    let ents = populate_script(&mut s, N, "demo");
    let id = load_script_systems(s.world_mut(), "demo", DEMO, Some(&["w3_sparse", "w9_mark_changed"])).unwrap();
    // Frame 1: everything is new, so everything reads as changed.
    step(&mut s);
    let seen = |s: &bevy_app::App, e| get_script_component::<u32>(s.world(), e, "demo", "Seen");
    assert!(ents.iter().all(|&e| seen(&s, e).is_some()));
    for f in 2..6u32 {
        step(&mut s);
        let frame = s.world().resource::<ugc_host::UgcFrame>().0;
        let marked: Vec<usize> = (0..N).filter(|&i| seen(&s, ents[i]) == Some(frame)).collect();
        // w3 writes rows where i % 100 == frame % 100: exactly 1%.
        assert_eq!(marked.len(), N / 100, "frame {f}");
        assert!(marked.iter().all(|&i| i % 100 == (frame % 100) as usize), "{marked:?}");
    }
    // Host-side edit: the script must see exactly those entities change.
    for &i in &[5usize, 77, 901] {
        s.world_mut().get_mut::<Transform>(ents[i]).unwrap().translation.y += 1.0;
    }
    step(&mut s);
    let frame = s.world().resource::<ugc_host::UgcFrame>().0;
    let marked: Vec<usize> = (0..N).filter(|&i| seen(&s, ents[i]) == Some(frame)).collect();
    let mut want: Vec<usize> = vec![5, 77, 901];
    want.extend((0..N).filter(|i| i % 100 == (frame % 100) as usize));
    want.sort();
    want.dedup();
    assert_eq!(marked, want);
    assert!(s.world().resource::<UgcScripts>().status(id).disabled.is_none());
}

#[test]
fn w6_churn_keeps_population_and_ownership() {
    let mut s = script_app(UgcConfig::default());
    let id = load_script_systems(s.world_mut(), "demo", DEMO, Some(&["w6_seed", "w6_churn"])).unwrap();
    for _ in 0..50 {
        step(&mut s);
    }
    let st = s.world().resource::<UgcScripts>().status(id);
    assert!(st.disabled.is_none(), "{st:?}");
    assert_eq!(st.rejected_cmds, 0, "{st:?}");
    let w = s.world_mut();
    let n = w.query::<&ugc_host::ScriptOwned>().iter(w).count();
    assert_eq!(n, 1000);
    assert_eq!(st.spawned_alive, 1000);
}

#[test]
fn w7_messages_flow_between_systems() {
    const N: usize = 3000;
    let mut s = script_app(UgcConfig::default());
    let ents = populate_script(&mut s, N, "demo");
    let id = load_script_systems(s.world_mut(), "demo", DEMO, Some(&["w7_emit", "w7_apply"])).unwrap();
    for _ in 0..10 {
        step(&mut s);
    }
    let st = s.world().resource::<UgcScripts>().status(id);
    assert!(st.disabled.is_none(), "{st:?}");
    let hit: usize = ents
        .iter()
        .enumerate()
        .filter(|&(i, &e)| get_script_component::<f32>(s.world(), e, "demo", "Health").unwrap() != health(i))
        .count();
    // 3 hits per frame (one per 1000), applied the frame after: 9 frames' worth.
    assert_eq!(hit, 27, "{st:?}");
}

#[test]
fn all_demo_systems_load_together() {
    let mut s = script_app(UgcConfig::default());
    populate_script(&mut s, 500, "demo");
    let id = ugc_host::load_script(s.world_mut(), "demo", DEMO).unwrap();
    for _ in 0..20 {
        step(&mut s);
    }
    let st = s.world().resource::<UgcScripts>().status(id);
    assert!(st.disabled.is_none(), "{st:?}");
    assert_eq!(st.systems.len(), 12, "{:?}", st.systems);
}
