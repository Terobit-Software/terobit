//! The terobit client.
#![cfg_attr(feature = "dev", windows_subsystem = "windows")]

use bevy::app::{App, AppExit};
use runtime_assets::RuntimeAssetsPlugins;
use runtime_core::plugins::RuntimeCorePlugins;
use runtime_render::plugins::RuntimeRenderPlugins;
use runtime_sandbox::RuntimeSandboxPlugin;
use runtime_window::plugins::RuntimeWindowPlugins;

fn main() -> AppExit {
    // keeps the file logging guard alive until the app exits
    let _guard = runtime_logging::init_logging("Terobit", "Client");

    let mut app = App::new();
    app.add_plugins((
        RuntimeCorePlugins,
        RuntimeAssetsPlugins,
        RuntimeWindowPlugins,
        RuntimeRenderPlugins,
        RuntimeSandboxPlugin,
    ));

    #[cfg(feature = "dev")]
    app.add_plugins(client_dev::ClientDevPlugin);

    app.run()
}
