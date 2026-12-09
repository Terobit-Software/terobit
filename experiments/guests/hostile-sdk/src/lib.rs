//! Hostile scripts written with the SDK: each system tries to break one rule
//! the host must enforce. `ugc-host/tests/hostile.rs` loads this and checks
//! the world is unharmed.

use ugc_sdk::prelude::*;

#[derive(Component, Clone, Copy)]
#[repr(C)]
pub struct Junk(pub [u8; 64]);

/// Write NaN/inf/huge values into an engine component.
#[system]
fn nan_writer(mut q: Query<&mut Transform>) {
    for (i, mut t) in q.iter_mut().enumerate() {
        match i % 3 {
            0 => t.translation.x = f32::NAN,
            1 => t.scale = Vec3::new(f32::INFINITY, 1.0, 1.0),
            _ => t.rotation = Quat { x: 0.0, y: 0.0, z: 0.0, w: 0.0 },
        }
    }
}

/// Despawn every entity it can see, none of which it owns.
#[system]
fn despawn_all(q: Query<Entity, With<Transform>>, mut cmd: Commands) {
    for e in q.iter() {
        cmd.despawn(e);
        cmd.remove::<Transform>(e);
        cmd.insert(e, Transform::from_xyz(9.0, 9.0, 9.0));
    }
}

/// Forge entity handles: random bits, a likely-valid index with a stale
/// generation, and placeholders.
#[system]
fn forge(time: Res<Time>, mut cmd: Commands) {
    let f = time.frame() as u64;
    for i in 0..64u64 {
        let bits = (i.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ f) | ((i % 3) << 32);
        cmd.despawn(Entity(bits));
        cmd.insert(Entity(bits), Junk([0xAB; 64]));
    }
}

/// Spawn far more than any per-frame cap.
#[system]
fn spawn_spam(mut cmd: Commands) {
    for _ in 0..10_000 {
        cmd.spawn((Junk([1; 64]),));
    }
}

/// Run forever (epoch interruption must stop it).
#[system]
fn spin(time: Res<Time>, mut acc: Local<u64>) {
    let mut x = time.frame() as u64;
    loop {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
        *acc ^= x;
        if *acc == 42 && x == 7 {
            break;
        }
    }
}

#[inline(never)]
fn rec(n: u64, buf: &mut [u8; 256]) -> u64 {
    buf[(n % 256) as usize] = n as u8;
    let mut b = [0u8; 256];
    b[0] = buf[1];
    if n == u64::MAX { 0 } else { rec(n + 1, &mut b) + b[(n % 7) as usize] as u64 }
}

/// Unbounded recursion (stack limit must stop it).
#[system]
fn recurse(mut out: Local<u64>) {
    let mut b = [0u8; 256];
    *out = rec(0, &mut b);
}

/// Allocate until something gives (memory limiter must stop it).
#[system]
fn mem_bomb(mut keep: Local<Vec<Vec<u8>>>) {
    loop {
        keep.push(vec![7u8; 1 << 20]);
    }
}

/// Panic (wasm `unreachable`).
#[system]
fn boom() {
    panic!("boom");
}
