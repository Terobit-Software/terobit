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
/// Add after `runtime_core::plugins::CorePlugins` and before
/// `runtime_render::plugins::RenderPlugins`.
pub struct WindowPlugins;

impl PluginGroup for WindowPlugins {
    fn build(self) -> PluginGroupBuilder {
        PluginGroupBuilder::start::<Self>()
            .add(InputPlugin)
            .add(WindowPlugin::default())
            .add(AccessibilityPlugin)
            // After `AssetPlugin` in `CorePlugins`, for custom cursors.
            .add(WinitPlugin::default())
    }
}
