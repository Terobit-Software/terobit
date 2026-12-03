//! The terobit client.

use bevy::app::{App, AppExit};
use runtime_core::plugins::RuntimeCorePlugins;
use runtime_render::plugins::RuntimeRenderPlugins;
use runtime_window::plugins::WindowPlugins;

fn main() -> AppExit {
    App::new()
        .add_plugins((RuntimeCorePlugins, WindowPlugins, RuntimeRenderPlugins))
        .run()
}
