//! The terobit client.

use bevy::{
    a11y::AccessibilityPlugin,
    app::{App, AppExit},
    input::InputPlugin,
    window::WindowPlugin,
    winit::WinitPlugin,
};
use runtime_core::plugins::CorePlugins;
use runtime_render::plugins::RenderPlugins;

fn main() -> AppExit {
    App::new()
        .add_plugins(CorePlugins)
        .add_plugins((
            InputPlugin,
            WindowPlugin::default(),
            AccessibilityPlugin,
            // After `AssetPlugin` in `CorePlugins`, for custom cursors.
            WinitPlugin::default(),
        ))
        .add_plugins(RenderPlugins)
        .run()
}
