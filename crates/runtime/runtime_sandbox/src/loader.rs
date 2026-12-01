use bevy::ecs::system::Commands;
use bevy::ecs::{
    event::Event,
    observer::On,
    system::Res,
    world::{Mut, World},
};
use bevy::time::Time;
use runtime_assets::module_imports::{ModuleImportError, check_module_imports};
use runtime_assets::{
    PackReadEvent,
    pack::AssetHandle,
    registry::{PackFileError, PackRegistry},
};
use runtime_consts::sandbox::WASM_CYCLE_TICKS;

use crate::HostState;
use crate::host::state::with_world;

/// asks the sandbox to load a module from the loaded pack
#[derive(Event)]
pub struct LoadModuleEvent {
    /// the module's handle in the pack
    pub handle: AssetHandle,
}

use snafu::{ResultExt, Snafu};

mod prep;
pub use prep::prep_instance;

/// a module that couldn't be loaded and started
#[derive(Debug, Snafu)]
pub enum ModuleLoadError {
    /// failed to read module `handle` from the loaded pack
    #[snafu(display("failed to read module `{handle}` from the loaded pack"))]
    Read {
        /// the handle involved
        handle: AssetHandle,
        /// the error underneath
        source: PackFileError,
    },
    /// refusing to load module `handle`
    #[snafu(display("refusing to load module `{handle}`"))]
    Imports {
        /// the handle involved
        handle: AssetHandle,
        /// the error underneath
        source: ModuleImportError,
    },
}

fn get_module_bytes(
    handle: &AssetHandle,
    registry: &PackRegistry,
) -> Result<Vec<u8>, ModuleLoadError> {
    // an archive's chunks are hash checked as they're read, a dev directory's
    // files aren't checked at all
    let bytes = registry.read_module(handle).context(ReadSnafu {
        handle: handle.clone(),
    })?;

    // packs are checked when they're written, but a pack can come from
    // anywhere. these are the exact bytes `load_module` compiles
    check_module_imports(&bytes).context(ImportsSnafu {
        handle: handle.clone(),
    })?;

    Ok(bytes)
}

/// loads every module of a freshly read pack
#[allow(
    clippy::needless_pass_by_value,
    reason = "bevy system params are taken by value"
)]
pub fn observe_pack_read_event(
    event: On<PackReadEvent>,
    registry: Res<PackRegistry>,
    mut commands: Commands,
) {
    let handles = registry.module_handles();
    tracing::info!(
        "Pack read for {:?}, loading {} modules",
        event.target,
        handles.len()
    );

    for handle in handles {
        commands.trigger(LoadModuleEvent { handle });
    }
}

#[allow(
    clippy::needless_pass_by_value,
    reason = "bevy system params are taken by value"
)]
/// loads the module a [`LoadModuleEvent`] names and runs its main entrypoint
pub fn observe_load_module_event(
    event: On<LoadModuleEvent>,
    registry: Res<PackRegistry>,
    mut commands: Commands,
) {
    let handle = event.handle.clone();
    tracing::info!("New load module request from {}", handle);

    match get_module_bytes(&handle, &registry) {
        Ok(bytes) => commands.queue(move |world: &mut World| load_module(world, handle, &bytes)),
        Err(e) => tracing::error!("{}", snafu::Report::from_error(&e)),
    }
}

/// compiles, instantiates and preps `bytes` as a module named `handle`, and
/// adds it to the sandbox. any failure is logged
pub fn load_module(world: &mut World, handle: impl std::fmt::Display, bytes: &[u8]) {
    let loaded_at = world.resource::<Time>().elapsed();

    world.resource_scope(|world, mut sandbox: Mut<crate::RuntimeSandboxResource>| {
        let crate::RuntimeSandboxResource {
            engine,
            instances,
            linker,
        } = &mut *sandbox;

        let module = match wasmtime::Module::new(engine, bytes) {
            Ok(m) => m,
            Err(e) => {
                tracing::error!("Failed to compile module `{}`: {:?}", handle, e);
                return;
            }
        };

        // every module gets its own store, so modules can't see or corrupt each
        // other's state
        let mut store = wasmtime::Store::new(engine, HostState::new());
        store.limiter(|state| &mut state.limits);

        // instantiation may run the module's start function, so give it a cycle
        // budget
        store.set_epoch_deadline(WASM_CYCLE_TICKS);

        let v = match with_world(&mut store, world, |store| {
            linker.instantiate(store, &module)
        }) {
            Ok(v) => v,
            Err(e) => {
                tracing::error!("Failed to instantiate module `{}`: {:?}", handle, e);
                return;
            }
        };

        tracing::info!("Loaded module `{}`", handle);
        let mut module = crate::ModuleInstance {
            name: handle.to_string(),
            instance: v,
            store,
            loaded_at,
            frame: 0,
            tick: 0,
            frame_info: terobit_v1_abi::frame_info::FrameInfo::default(),
            poisoned: false,
        };

        if let Err(e) = crate::handles::init_pool(&v, &mut module.store) {
            tracing::error!(
                "Failed to set up the handle pool of `{}`: {}",
                handle,
                snafu::Report::from_error(&e)
            );
            module.poison(&format!("handle pool export of `{handle}` trapped"));
            instances.push(module);
            return;
        }

        match with_world(&mut module.store, world, |store| prep_instance(&v, store)) {
            Ok(()) => {
                crate::host::mirror::writeback_instance(&v, &mut module.store, world);
                if let Err(e) =
                    crate::commands::read_and_apply_commands(&v, &mut module.store, world)
                {
                    tracing::error!("load module failed: {:?}", e);
                    module.poison(&format!("error while loading buffer: {e:?}"));
                }
            }
            // main never ran, so the guest is clean; nothing was queued
            Err(e @ prep::InstancePrepError::NoMainEntryPoint { .. }) => {
                tracing::error!(
                    "Failed to prep module `{}`: {}",
                    handle,
                    snafu::Report::from_error(&e)
                );
            }
            // main trapped partway: drop whatever it queued and stop running it
            Err(e @ prep::InstancePrepError::MainFailed { .. }) => {
                tracing::error!(
                    "Failed to prep module `{}`: {}",
                    handle,
                    snafu::Report::from_error(&e)
                );
                module.poison(&format!("main of `{handle}` trapped"));
            }
        }

        instances.push(module);
    });
}
