//! Runs realm modules as sandboxed wasm: loading them from a pack, calling
//! their update stages, and giving them host functions.

use bevy::{
    ecs::{resource::Resource, schedule::SystemSet},
    prelude::{App, First, FixedUpdate, IntoScheduleConfigs, Plugin, Update},
};
use runtime_consts::sandbox::WASM_EPOCH_TICK;

/// runs modules. needs `TimePlugin` for the physics stages, which run on its
/// fixed clock
pub struct RuntimeSandboxPlugin;

/// the module stages that run once per physics tick, in `FixedUpdate`.
///
/// the sandbox orders them against each other
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum SandboxSystems {
    /// the pre-physics stage
    PrePhysics,
    /// the post-physics stage
    PostPhysics,
}

mod host;
mod loader;
#[cfg(test)]
mod tests;
mod update;
pub use host::state::HostState;
pub use loader::*;

/// A loaded module and the per-module state the host tracks for it.
pub struct ModuleInstance {
    /// What the module was loaded as, for logs
    pub name: String,
    /// The actual instance
    pub instance: wasmtime::Instance,
    /// This module's store
    pub store: wasmtime::Store<HostState>,
    /// `Time::elapsed()` when the module was loaded.
    pub loaded_at: std::time::Duration,
    /// Set once a call into the module traps. A trap doesn't unwind, so the
    /// guest may be stuck mid-write (held `RefCell` borrows, a heap left
    /// mid-allocation). The host never calls into a poisoned instance again.
    pub poisoned: bool,
}

impl ModuleInstance {
    /// Marks the module dead after a trap so the host stops touching it.
    pub fn poison(&mut self, reason: &str) {
        if !self.poisoned {
            tracing::error!(
                "poisoning module instance, it will no longer run: {}",
                reason
            );
        }
        self.poisoned = true;
    }
}

/// the wasm engine, every loaded module, and the host functions they link
/// against
#[derive(Resource)]
pub struct RuntimeSandboxResource {
    /// the engine every module is compiled and run with
    pub engine: wasmtime::Engine,
    /// every loaded module, in load order
    pub instances: Vec<ModuleInstance>,
    /// the host functions modules import
    pub linker: wasmtime::Linker<HostState>,
}

impl Plugin for RuntimeSandboxPlugin {
    fn build(&self, app: &mut App) {
        let mut config = wasmtime::Config::default();
        config.epoch_interruption(true);

        let engine = match wasmtime::Engine::new(&config) {
            Ok(v) => v,
            #[allow(clippy::panic, reason = "no sandbox can run without an engine")]
            Err(e) => panic!("FAILED TO MAKE WASM ENGINE: {e}"),
        };
        tracing::info!("Created wasm engine");

        spawn_epoch_ticker(&engine);

        let mut linker = wasmtime::Linker::new(&engine);
        tracing::info!("Created wasm linker");

        // link logging
        match host::log::link(&mut linker) {
            Ok(()) => tracing::info!("Linked host log"),
            Err(e) => tracing::error!("FAILED to link host log with reason {}", e),
        }

        app.insert_resource(RuntimeSandboxResource {
            engine,
            instances: Vec::new(),
            linker,
        });
        tracing::info!("Inserted resource");

        app.add_observer(observe_load_module_event);
        app.add_observer(observe_pack_read_event);

        // once per physics tick: 0 to 4 times a frame
        app.configure_sets(
            FixedUpdate,
            SandboxSystems::PrePhysics.before(SandboxSystems::PostPhysics),
        );
        app.add_systems(
            FixedUpdate,
            (
                update::pre_physics_update.in_set(SandboxSystems::PrePhysics),
                update::post_physics_update.in_set(SandboxSystems::PostPhysics),
            ),
        );
        app.add_systems(Update, update::pre_render_update);
        // the previous frame has been rendered by the time `First` runs
        app.add_systems(First, update::post_render_update);
    }
}

/// increments the engine's epoch every `WASM_EPOCH_TICK` so store deadlines
/// measure wall-clock time. holds only a weak handle, so the thread exits once
/// the engine is dropped
fn spawn_epoch_ticker(engine: &wasmtime::Engine) {
    let weak = engine.weak();
    let spawned = std::thread::Builder::new()
        .name("wasm-epoch-ticker".into())
        .spawn(move || loop {
            std::thread::sleep(WASM_EPOCH_TICK);
            match weak.upgrade() {
                Some(engine) => engine.increment_epoch(),
                None => break,
            }
        });

    match spawned {
        Ok(_) => tracing::info!("Started wasm epoch ticker ({:?})", WASM_EPOCH_TICK),
        #[allow(
            clippy::panic,
            reason = "without the ticker a looping guest is never interrupted"
        )]
        Err(e) => panic!("FAILED TO START WASM EPOCH TICKER: {e}"),
    }
}
