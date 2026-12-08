//! Plugin groups for windowing.

use bevy::{
    a11y::AccessibilityPlugin,
    app::{PluginGroup, PluginGroupBuilder},
    input::InputPlugin,
    window::WindowPlugin,
    winit::WinitPlugin,
};

/// The plugins for a windowed app: input, the window, accessibility and the
/// winit runner.
///
/// Add after `runtime_assets::plugins::RuntimeAssetsPlugins` and before
/// `runtime_render::plugins::RuntimeRenderPlugins`.
pub struct RuntimeWindowPlugins;

impl PluginGroup for RuntimeWindowPlugins {
    fn build(self) -> PluginGroupBuilder {
        PluginGroupBuilder::start::<Self>()
            .add(InputPlugin)
            .add(WindowPlugin::default())
            .add(AccessibilityPlugin)
            // After `AssetPlugin` in `RuntimeAssetsPlugins`, for custom cursors.
            .add(WinitPlugin::default())
    }
}
