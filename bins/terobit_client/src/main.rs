//! The terobit client.

use bevy::app::{App, AppExit};
use client_dev::ClientDevPlugin;
use runtime_assets::plugins::RuntimeAssetsPlugins;
use runtime_core::plugins::RuntimeCorePlugins;
use runtime_render::plugins::RuntimeRenderPlugins;
use runtime_window::plugins::RuntimeWindowPlugins;

fn main() -> AppExit {
    App::new()
        .add_plugins((
            RuntimeCorePlugins,
            RuntimeAssetsPlugins,
            RuntimeWindowPlugins,
            RuntimeRenderPlugins,
            ClientDevPlugin,
        ))
        .run()
}
