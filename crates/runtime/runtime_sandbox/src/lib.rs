//! Runs realm modules as sandboxed wasm: loading them from a pack, calling
//! their update stages, and giving them host functions for entities,
//! components, queries and physics.

use bevy::{
    app::{RunFixedMainLoop, RunFixedMainLoopSystems},
    ecs::{resource::Resource, schedule::SystemSet},
    prelude::{App, First, FixedUpdate, IntoScheduleConfigs, Plugin, PostUpdate, Update},
};
use runtime_consts::sandbox::WASM_EPOCH_TICK;

/// runs modules. needs `TimePlugin` for the physics stages, which run on its
/// fixed clock
pub struct RuntimeSandboxPlugin;

/// the module stages that run once per physics tick, in `FixedUpdate`.
///
/// the sandbox orders them against each other; whoever adds physics orders them
/// around its step (`runtime_core` does, against `PhysicsSystems`)
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum SandboxSystems {
    /// the pre-physics stage, with its mirror sync, writeback and command
    /// apply. before the physics sync, so its commands reach this tick
    PrePhysics,
    /// the post-physics stage, after the physics step and sync out
    PostPhysics,
}

mod abi;
#[doc(hidden)]
#[allow(clippy::panic, reason = "bench setup aborts on a broken fixture")]
pub mod bench_support;
pub mod commands;
pub mod contacts;
pub mod direct;
pub mod frame_info;
#[cfg(any(test, feature = "fuzzing"))]
#[doc(hidden)]
#[allow(
    clippy::panic,
    clippy::indexing_slicing,
    reason = "fuzz harness: a panic is how a found divergence is reported"
)]
pub mod fuzz;
pub mod handles;
#[allow(
    unsafe_code,
    reason = "wasm host functions read and write guest linear memory"
)]
mod host;
mod loader;
pub mod mirror;
pub mod owned;
pub mod physics_guard;
pub mod physics_query;
pub mod render;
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
    /// Frame number the next frame info write will carry, starting at 0.
    pub frame: u64,
    /// Physics ticks run since the module was loaded: the tick in progress
    /// during the physics stages, the last completed one otherwise.
    pub tick: u64,
    /// What was last written into the guest's frame info buffer. The frame
    /// fields are set once per frame and the tick fields before each physics
    /// stage, and the whole of it is written each time.
    pub frame_info: terobit_v1_abi::frame_info::FrameInfo,
    /// Set once a call into the module traps. A trap doesn't unwind, so the
    /// guest may be stuck mid-write (held `RefCell` borrows, a half-encoded
    /// command, a heap left mid-allocation). The host never calls into or reads
    /// from a poisoned instance again.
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
        let state = self.store.data_mut();
        state.handles = handles::HandleTable::default();
        state.queries = direct::QueryRegistry::default();
        state.mirrors = mirror::MirrorRegistry::default();
        state.contacts = contacts::ContactQueue::default();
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

        let pending_title = host::window::PendingTitle::default();
        match host::window::link(&mut linker, &pending_title) {
            Ok(()) => tracing::info!("Linked host set_title"),
            Err(e) => tracing::error!("FAILED to link host set_title with reason {}", e),
        }
        app.insert_resource(pending_title);

        match host::flush::link(&mut linker) {
            Ok(()) => tracing::info!("Linked host flush_commands"),
            Err(e) => tracing::error!("FAILED to link host flush_commands with reason {}", e),
        }

        match host::mirror::link(&mut linker) {
            Ok(()) => tracing::info!("Linked host MIRROR query calls"),
            Err(e) => tracing::error!("FAILED to link host MIRROR query calls with reason {}", e),
        }

        match host::physics::link(&mut linker) {
            Ok(()) => tracing::info!("Linked host physics query and handle calls"),
            Err(e) => tracing::error!("FAILED to link host physics query calls with reason {}", e),
        }

        match host::query::link(&mut linker) {
            Ok(()) => tracing::info!("Linked host DIRECT query calls"),
            Err(e) => tracing::error!("FAILED to link host DIRECT query calls with reason {}", e),
        }

        app.insert_resource(RuntimeSandboxResource {
            engine,
            instances: Vec::new(),
            linker,
        });
        tracing::info!("Inserted resource");

        app.init_resource::<owned::ModuleDespawnLog>();
        app.add_observer(owned::on_module_owned_removed);
        app.add_observer(owned::on_foreign_held_removed);
        app.init_resource::<contacts::ContactRouting>();
        app.add_observer(contacts::on_owned_collider_removed);
        app.add_observer(physics_guard::on_physics_removed);
        app.init_resource::<physics_guard::PhysicsWatchdog>();
        mirror::journal::observe_structure(app.world_mut());
        app.add_observer(observe_load_module_event);
        app.add_observer(observe_pack_read_event);

        // once per frame, after the clocks advance and before the fixed loop,
        // so the first tick already sees this frame's fields
        app.add_systems(
            RunFixedMainLoop,
            frame_info::write_frame_fields.in_set(RunFixedMainLoopSystems::BeforeFixedMainLoop),
        );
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
        app.add_systems(Update, host::window::apply_pending_title);
        app.init_resource::<render::ModuleRenderCache>();
        // after every stage's commands are applied, so new meshes draw this
        // frame
        app.add_systems(PostUpdate, render::apply_module_render);
    }
}

/// increments the engine's epoch every `WASM_EPOCH_TICK` so store deadlines
/// measure wall-clock time. holds only a weak handle, so the thread exits once
/// the engine is dropped
fn spawn_epoch_ticker(engine: &wasmtime::Engine) {
    let weak = engine.weak();
    let spawned = std::thread::Builder::new()
        .name("wasm-epoch-ticker".into())
        .spawn(move || {
            loop {
                std::thread::sleep(WASM_EPOCH_TICK);
                match weak.upgrade() {
                    Some(engine) => engine.increment_epoch(),
                    None => break,
                }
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
