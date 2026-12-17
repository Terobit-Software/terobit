use bevy::{
    ecs::system::{Res, ResMut},
    prelude::On,
};
use runtime_assets::{
    assets_dir::{types::AssetHandle, PackRegistry},
    PackSuccessfullyLoadedEvent,
};

use crate::RuntimeSandboxResources;

fn load_module(
    handle: &AssetHandle,
    resources: &Res<RuntimeSandboxResources>,
    registry: &ResMut<PackRegistry>,
) {
}

pub(crate) fn new_pack_loaded_observer(
    event: On<PackSuccessfullyLoadedEvent>,
    registry: ResMut<PackRegistry>,
    resources: Res<RuntimeSandboxResources>,
) {
    let modules = &event.modules;

    for module in modules {
        load_module(&module, &resources, &registry);
    }
}
