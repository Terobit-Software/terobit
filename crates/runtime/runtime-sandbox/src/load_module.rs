use bevy::{
    ecs::system::{Res, ResMut},
    prelude::On,
};
use runtime_assets::{
    assets_dir::{types::AssetHandle, PackRegistry},
    PackSuccessfullyLoadedEvent,
};
use tracing::error;

use crate::RuntimeSandboxResources;

fn load_module(
    handle: &AssetHandle,
    resources: &mut ResMut<RuntimeSandboxResources>,
    registry: &ResMut<PackRegistry>,
) {
    tracing::info!(
        "Loading a module with handle: `{}` into the sandbox",
        handle
    );

    let (path, entry) = match registry.resolve_handle_and_entry(handle) {
        Some(v) => v,
        None => {
            error!(
                "Could not resolve handle to path while loading module, handle was `{}`",
                handle
            );
            return;
        }
    };

    let data = match entry.source.resolve_path(path) {
        Some(v) => v,
        None => {
            error!(
                "Could not resolve handle to source while loading module, handle was `{}` and path was `{}`",
                handle,
                path.display()
            );
            return;
        }
    };

    let module = match wasmtime::Module::from_binary(&resources.engine, &data) {
        Ok(v) => v,
        Err(e) => {
            error!("Failed to create module from binary, error {e}");
            return;
        }
    };

    let instance = match resources.linker.instantiate(&mut resources.store, &module) {
        Ok(v) => v,
        Err(e) => {
            error!("Failed to create instantiate from module, error {e}");
            return;
        }
    };

    resources.instances.push(instance);
}

pub(crate) fn new_pack_loaded_observer(
    event: On<PackSuccessfullyLoadedEvent>,
    registry: ResMut<PackRegistry>,
    resources: ResMut<RuntimeSandboxResources>,
) {
    let modules = &event.modules;

    for module in modules {
        load_module(&module, &resources, &registry);
    }
}
