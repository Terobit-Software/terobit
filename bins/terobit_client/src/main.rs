//! The terobit client.

use bevy::app::{App, AppExit};
use runtime_core::plugins::CorePlugins;
use runtime_render::plugins::RenderPlugins;
use runtime_window::plugins::WindowPlugins;

fn main() -> AppExit {
    App::new()
        .add_plugins((CorePlugins, WindowPlugins, RenderPlugins))
        .run()
}
