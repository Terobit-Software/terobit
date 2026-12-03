//! Plugin groups for assets.

use bevy::{
    app::{PluginGroup, PluginGroupBuilder},
    asset::AssetPlugin,
};

/// The Bevy asset plugins.
///
/// Add after `runtime_core::plugins::RuntimeCorePlugins` and before
/// `runtime_window::plugins::RuntimeWindowPlugins` and
/// `runtime_render::plugins::RuntimeRenderPlugins`.
pub struct RuntimeAssetsPlugins;

impl PluginGroup for RuntimeAssetsPlugins {
    fn build(self) -> PluginGroupBuilder {
        PluginGroupBuilder::start::<Self>().add(AssetPlugin::default())
    }
}
