//! The terobit client.

use bevy::app::{App, AppExit};
use runtime_assets::plugins::RuntimeAssetsPlugins;
use runtime_core::plugins::RuntimeCorePlugins;
use runtime_render::plugins::RuntimeRenderPlugins;
use runtime_window::plugins::RuntimeWindowPlugins;

fn main() -> AppExit {
    let mut app = App::new();
    app.add_plugins((
        RuntimeCorePlugins,
        RuntimeAssetsPlugins,
        RuntimeWindowPlugins,
        RuntimeRenderPlugins,
    ));

    #[cfg(feature = "dev")]
    app.add_plugins(client_dev::ClientDevPlugin);

    app.run()
}
