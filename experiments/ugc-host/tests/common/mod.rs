#![allow(dead_code)]

pub mod wat;

use std::time::Duration;

use bevy_app::App;
use bevy_ecs::prelude::*;
use bevy_time::Time;
use bevy_transform::components::Transform;
use ugc_host::{UgcConfig, UgcScriptingPlugin, insert_script_component};

pub const DEMO: &[u8] = include_bytes!("../wasm/demo_script.wasm");
pub const HOSTILE: &[u8] = include_bytes!("../wasm/hostile_sdk.wasm");
/// The demo script built with `ugc-sdk/backend-direct` (zero-copy D2 path).
pub const DEMO_DIRECT: &[u8] = include_bytes!("../wasm/demo_script_direct.wasm");

/// `UGC_TEST_BACKEND=direct` runs the parity and delta suites on D2.
pub fn direct() -> bool {
    std::env::var("UGC_TEST_BACKEND").as_deref() == Ok("direct")
}
pub const HOSTILE_DIRECT: &[u8] = include_bytes!("../wasm/hostile_sdk_direct.wasm");
pub fn hostile() -> &'static [u8] {
    if direct() { HOSTILE_DIRECT } else { HOSTILE }
}
pub fn demo() -> &'static [u8] {
    if direct() { DEMO_DIRECT } else { DEMO }
}
pub const DT: f32 = 1.0 / 60.0;

/// Plain-data mirrors of the demo script's components.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct Vel(pub [f32; 3]);
#[derive(Component, Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct Health(pub f32);
#[derive(Component, Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct Target(pub u64);

pub fn transform(i: usize) -> Transform {
    let f = i as f32;
    Transform::from_xyz(f * 0.25, (f * 0.37).sin() * 10.0, -f * 0.5)
}
pub fn vel(i: usize) -> [f32; 3] {
    let f = i as f32;
    [(f * 0.11).cos(), 1.0 + (f % 7.0) * 0.1, (f * 0.05).sin()]
}
pub fn health(i: usize) -> f32 {
    (i % 50) as f32 * 0.01 + 0.005
}
pub fn target(i: usize, n: usize) -> usize {
    (i * 7 + 3) % n
}

pub fn script_app(config: UgcConfig) -> App {
    let mut app = App::new();
    app.add_plugins(UgcScriptingPlugin { config });
    app.insert_resource(Time::<()>::default());
    app
}

/// Spawn `n` entities with Transform plus the demo script's components.
pub fn populate_script(app: &mut App, n: usize, module: &str) -> Vec<Entity> {
    let w = app.world_mut();
    let ents: Vec<Entity> = (0..n).map(|i| w.spawn(transform(i)).id()).collect();
    for (i, &e) in ents.iter().enumerate() {
        insert_script_component(w, e, module, "Vel", Vel(vel(i))).unwrap();
        insert_script_component(w, e, module, "Health", Health(health(i))).unwrap();
        insert_script_component(w, e, module, "Target", Target(ents[target(i, n)].to_bits())).unwrap();
    }
    ents
}

pub fn native_app() -> App {
    let mut app = App::new();
    app.insert_resource(Time::<()>::default());
    app
}

pub fn populate_native(app: &mut App, n: usize) -> Vec<Entity> {
    let w = app.world_mut();
    let ents: Vec<Entity> = (0..n).map(|i| w.spawn((transform(i), Vel(vel(i)), Health(health(i)))).id()).collect();
    for (i, &e) in ents.iter().enumerate() {
        w.entity_mut(e).insert(Target(ents[target(i, n)].to_bits()));
    }
    ents
}

pub fn step(app: &mut App) {
    app.world_mut().resource_mut::<Time>().advance_by(Duration::from_secs_f32(DT));
    app.update();
}
