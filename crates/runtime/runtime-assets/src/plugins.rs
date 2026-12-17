//! Plugin groups for assets.

use bevy::{
    app::{App, Plugin, PluginGroup, PluginGroupBuilder},
    asset::AssetPlugin,
};
use runtime_assets_dir::PackRegistry;

use crate::requested_load_pack_from_path;

/// The Bevy asset plugins.
///
/// Add after `runtime_core::plugins::RuntimeCorePlugins` and before
/// `runtime_window::plugins::RuntimeWindowPlugins` and
/// `runtime_render::plugins::RuntimeRenderPlugins`.
pub struct RuntimeAssetsPlugins;

impl PluginGroup for RuntimeAssetsPlugins {
    fn build(self) -> PluginGroupBuilder {
        PluginGroupBuilder::start::<Self>()
            .add(AssetPlugin::default())
            .add(RuntimeAssetPlugin)
    }
}

struct RuntimeAssetPlugin;

impl Plugin for RuntimeAssetPlugin {
    fn build(&self, app: &mut App) {
        tracing::info!("RuntimeAssetPlugin added");
        app.init_resource::<PackRegistry>();
        app.add_observer(requested_load_pack_from_path);
    }
}
