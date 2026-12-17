//! Sandbox

use bevy::prelude::{Plugin, Resource};
use wasmtime::{Config, Engine, Store};

use crate::load_module::new_pack_loaded_observer;

mod load_module;

/// Plugin for handling sandboxing of modules. Must be added AFTER
/// `RuntimeAssetsPlugin` and `RuntimeCorePlugins`.
pub struct RuntimeSandboxPlugin;

impl Plugin for RuntimeSandboxPlugin {
    fn build(&self, app: &mut bevy::app::App) {
        tracing::info!("RuntimeSandboxPlugin added");

        let config = Config::default();
        // TODO: impl epoch interruption

        let engine = match Engine::new(&config) {
            Ok(v) => v,
            Err(e) => panic!("Failed to create wasmtime::Engine due to error {e}"),
        };

        let store = Store::new(&engine, ());

        let linker = wasmtime::Linker::new(&engine);

        app.insert_resource(RuntimeSandboxResources {
            config,
            engine,
            store,
            instances: Vec::new(),
            linker,
        });

        // ---- Observers -----

        app.add_observer(new_pack_loaded_observer);
    }
}

/// Resources that the sandbox depends on, mostly Wasmtime structs.
#[derive(Resource)]
pub struct RuntimeSandboxResources {
    /// Engine configuration.
    pub config: wasmtime::Config,
    /// Main engine.
    pub engine: wasmtime::Engine,
    /// State and store. Holds all instances/modules.
    pub store: wasmtime::Store<()>,
    /// The instances currently registered.
    pub instances: Vec<wasmtime::Instance>,
    /// The linker.
    pub linker: wasmtime::Linker<()>,
}
