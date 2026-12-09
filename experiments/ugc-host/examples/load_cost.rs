//! Cold costs of the SDK demo script: compile, precompiled (.cwasm) load,
//! and a full `load_script` (instantiate + metadata + system build).

#[path = "../tests/common/mod.rs"]
mod common;

use std::time::Instant;

use common::*;
use ugc_host::{UgcConfig, UgcEngine, load_script};
use wasmtime::Module;

fn med(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

fn main() {
    let mut app = script_app(UgcConfig::default());
    let engine = app.world().resource::<UgcEngine>().engine.clone();
    let compile = med((0..10).map(|_| { let t = Instant::now(); Module::new(&engine, DEMO).unwrap(); t.elapsed().as_secs_f64() * 1e3 }).collect());
    let bytes = Module::new(&engine, DEMO).unwrap().serialize().unwrap();
    // SAFETY: bytes were produced by this engine just above.
    let deser = med((0..10).map(|_| { let t = Instant::now(); unsafe { Module::deserialize(&engine, &bytes) }.unwrap(); t.elapsed().as_secs_f64() * 1e3 }).collect());
    let load = med((0..10).map(|i| { let t = Instant::now(); load_script(app.world_mut(), &format!("d{i}"), DEMO).unwrap(); t.elapsed().as_secs_f64() * 1e3 }).collect());
    println!("| demo_script.wasm | {} KiB |", DEMO.len() / 1024);
    println!("| compile (Module::new) | {compile:.1} ms |");
    println!("| precompiled load (Module::deserialize) | {deser:.2} ms |");
    println!("| load_script total (compile + instantiate + 12 systems) | {load:.1} ms |");
}
