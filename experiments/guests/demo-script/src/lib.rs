//! The benchmark workloads W1-W8 written against `ugc-sdk`, the way a UGC
//! author would write them. Native Bevy equivalents live in
//! `ugc-host/tests/parity.rs`; the test checks results match bit for bit.

use ugc_sdk::prelude::*;

#[derive(Component, Clone, Copy)]
#[repr(C)]
pub struct Vel(pub Vec3);

#[derive(Component, Clone, Copy)]
#[repr(C)]
pub struct Health(pub f32);

#[derive(Component, Clone, Copy)]
#[repr(C)]
pub struct Target(pub Entity);

/// Marks entities this script spawned (W6).
#[derive(Component, Clone, Copy)]
#[repr(C)]
pub struct Spark(pub u32);

#[derive(Message, Clone, Copy)]
#[repr(C)]
pub struct Hit {
    pub who: Entity,
    pub amount: f32,
    pub _pad: u32,
}

/// W1: read-only scan.
#[system]
fn w1_sum(q: Query<&Transform>, mut acc: Local<f32>) {
    let mut s = 0.0;
    for t in q.iter() {
        s += t.translation.x + t.translation.y + t.translation.z;
    }
    *acc += s;
}

/// W2: dense integrate.
#[system]
fn w2_integrate(time: Res<Time>, mut q: Query<(&Vel, &mut Transform)>) {
    let dt = time.delta_secs();
    for (v, mut t) in q.iter_mut() {
        t.translation += v.0 * dt;
    }
}

/// W3: read all, write ~1%.
#[system]
fn w3_sparse(time: Res<Time>, mut q: Query<&mut Transform>) {
    let k = (time.frame() % 100) as usize;
    let dt = time.delta_secs();
    for (i, mut t) in q.iter_mut().enumerate() {
        if i % 100 == k && t.translation.y > -1.0e9 {
            t.translation.x += dt;
        }
    }
}

/// W4: chase another entity (random access through `get`).
#[system]
fn w4_chase(time: Res<Time>, targets: Query<(Entity, &Target)>, mut pos: Query<&mut Transform>) {
    let dt = time.delta_secs();
    for (e, t) in targets.iter() {
        let Some(tp) = pos.get_mut(t.0).map(|t| t.translation) else { continue };
        if let Some(mut me) = pos.get_mut(e) {
            let p = me.translation;
            me.translation = p + (tp - p) * (dt * 0.1);
        }
    }
}

/// W5 (B2): script component staged from the ECS.
#[system]
fn w5_health(time: Res<Time>, mut q: Query<(&Vel, &mut Transform, &mut Health)>) {
    let dt = time.delta_secs();
    for (v, mut t, mut h) in q.iter_mut() {
        t.translation += v.0 * dt;
        let n = h.0 - dt;
        h.0 = if n < 0.0 { 100.0 } else { n };
    }
}

/// W5 (E): the same, with health kept in guest memory only.
#[system]
fn w5e_health(time: Res<Time>, mut q: Query<(Entity, &Vel, &mut Transform)>, mut hp: State<EntityMap<f32>>) {
    let dt = time.delta_secs();
    for (e, v, mut t) in q.iter_mut() {
        t.translation += v.0 * dt;
        let h = hp.entry(e).or_insert(100.0);
        let n = *h - dt;
        *h = if n < 0.0 { 100.0 } else { n };
    }
}

/// W6: structural churn on entities the script owns.
#[system]
fn w6_churn(time: Res<Time>, q: Query<(Entity, &Transform), With<Spark>>, mut cmd: Commands) {
    let k = (time.frame() % 100) as usize;
    for (i, (e, t)) in q.iter().enumerate() {
        if i % 100 == k {
            cmd.despawn(e);
            let p = t.translation;
            cmd.spawn((Transform::from_xyz(p.x, p.y, 1.0), Spark(time.frame())));
        }
    }
}

/// W6 setup: seed sparks once.
#[system]
fn w6_seed(mut done: Local<bool>, mut cmd: Commands) {
    if !*done {
        *done = true;
        for i in 0..1000 {
            cmd.spawn((Transform::from_xyz(i as f32, 0.0, 0.0), Spark(0)));
        }
    }
}

/// W7: messages, writer side (one hit per 1000 movers).
#[system]
fn w7_emit(time: Res<Time>, q: Query<Entity, With<Health>>, mut w: MessageWriter<Hit>) {
    for (i, e) in q.iter().enumerate() {
        if i % 1000 == (time.frame() % 1000) as usize {
            w.write(Hit { who: e, amount: 1.0, _pad: 0 });
        }
    }
}

/// W7: messages, reader side.
#[system]
fn w7_apply(mut r: MessageReader<Hit>, mut q: Query<&mut Health>) {
    let hits: Vec<Hit> = r.read().copied().collect();
    for h in hits {
        if let Some(mut hp) = q.get_mut(h.who) {
            hp.0 -= h.amount;
        }
    }
}

/// W8: frame globals only.
#[system]
fn w8_globals(time: Res<Time>, mut acc: Local<f32>) {
    *acc += time.delta_secs() + time.elapsed_secs() * 1e-6;
}

#[derive(Component, Clone, Copy)]
#[repr(C)]
pub struct Seen(pub u32);

/// Change detection: tag every entity whose Transform changed since this
/// system last ran with the current frame number.
#[system]
fn w9_mark_changed(time: Res<Time>, q: Query<Entity, Changed<Transform>>, mut cmd: Commands) {
    for e in q.iter() {
        cmd.insert(e, Seen(time.frame()));
    }
}
