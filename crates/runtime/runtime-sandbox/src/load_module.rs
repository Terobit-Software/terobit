use bevy::{
    ecs::system::{Res, ResMut},
    prelude::On,
};
use runtime_assets::{
    assets_dir::{types::AssetHandle, PackRegistry},
    PackSuccessfullyLoadedEvent,
};
use tracing::error;

use crate::{ModuleEntry, RuntimeSandboxResources};

fn load_module(
    handle: &AssetHandle,
    resources: &mut RuntimeSandboxResources,
    registry: &PackRegistry,
) {
    tracing::info!(
        "Loading a module with handle: `{}` into the sandbox",
        handle
    );

    let Some((path, entry)) = registry.resolve_handle_and_entry(handle) else {
        error!(
            "Could not resolve handle to path while loading module, handle was `{}`",
            handle
        );
        return;
    };

    let Some(data) = entry.source.resolve_path(path) else {
        error!(
            "Could not resolve handle to source while loading module, handle was `{}` and path was `{}`",
            handle,
            path.display()
        );
        return;
    };

    let module = match wasmtime::Module::from_binary(&resources.engine, &data) {
        Ok(v) => v,
        Err(e) => {
            error!("Failed to create module from binary, error {e}");
            return;
        }
    };

    let systems = module
        .exports()
        .filter_map(|v| {
            v.name()
                .strip_prefix(terobit_abi::exports::SYSTEM_FN_PREFIX)?
                .strip_suffix(terobit_abi::exports::SYSTEM_META_FN_SUFFIX)
                .map(str::to_owned)
        })
        .collect::<Vec<String>>();

    let instance = match resources.linker.instantiate(&mut resources.store, &module) {
        Ok(v) => v,
        Err(e) => {
            error!("Failed to create instantiate from module, error {e}");
            return;
        }
    };

    let entry = ModuleEntry {
        instance,
        system_names: systems,
    };

    resources.entries.push(entry);
}

pub(crate) fn new_pack_loaded_observer(
    event: On<PackSuccessfullyLoadedEvent>,
    registry: Res<PackRegistry>,
    mut resources: ResMut<RuntimeSandboxResources>,
) {
    let modules = &event.modules;

    for module in modules {
        load_module(module, &mut resources, &registry);
    }
}
