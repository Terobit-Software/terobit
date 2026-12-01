use bevy::{
    app::{
        PanicHandlerPlugin, PluginGroup, PluginGroupBuilder, TaskPoolPlugin,
        TerminalCtrlCHandlerPlugin,
    },
    asset::AssetPlugin,
    diagnostic::{DiagnosticsPlugin, FrameCountPlugin},
    state::app::StatesPlugin,
    time::TimePlugin,
    transform::TransformPlugin,
};
use runtime_assets::RuntimePackReaderPlugin;
pub use runtime_physics::PhysicsPlugin;
use runtime_run_flags::RuntimeRunFlagsPlugin;
use runtime_sandbox::RuntimeSandboxPlugin;

mod animation;
mod audio;
mod input;
mod picking;
mod render;
mod scene;
mod ui;
mod window;

pub use animation::RuntimeAnimationPlugins;
pub use audio::RuntimeAudioPlugins;
pub use input::RuntimeInputPlugins;
pub use picking::RuntimePickingPlugins;
pub use render::RuntimeRenderPlugins;
pub use scene::RuntimeScenePlugins;
pub use ui::RuntimeUiPlugins;
pub use window::RuntimeWindowPlugins;

pub struct RuntimeCorePlugins;

impl PluginGroup for RuntimeCorePlugins {
    fn build(self) -> PluginGroupBuilder {
        PluginGroupBuilder::start::<Self>()
            .add(PanicHandlerPlugin)
            .add(TaskPoolPlugin::default())
            .add(FrameCountPlugin)
            .add(TimePlugin)
            .add(TransformPlugin)
            .add(DiagnosticsPlugin)
            .add(TerminalCtrlCHandlerPlugin)
            .add(StatesPlugin)
            // registers the `pack://` asset source, which has to happen before `AssetPlugin`
            .add(RuntimePackReaderPlugin)
            // scene, window and render all need the `AssetServer`
            .add(AssetPlugin::default())
            .add(RuntimeRunFlagsPlugin)
            .add(RuntimeSandboxPlugin)
            // after the pack reader, whose `PackReadEvent` carries the realm's
            // physics settings, and after `TimePlugin`, for `Time<Fixed>`.
            // no interpolation: the client turns it on with
            // `RuntimeCorePlugins.set(PhysicsPlugin { interpolate: true })`
            .add(PhysicsPlugin::default())
    }
}

#[cfg(test)]
mod plugin_tests {
    use super::*;
    use bevy::prelude::*;

    #[test]
    fn adds_runtime_resources() {
        let mut app = App::new();
        app.add_plugins(RuntimeCorePlugins);

        assert!(
            app.world()
                .get_resource::<runtime_run_flags::RuntimeFlags>()
                .is_some()
        );
        assert!(
            app.world()
                .get_resource::<runtime_assets::RuntimePackConfig>()
                .is_some()
        );
        assert!(
            app.world()
                .get_resource::<runtime_physics::PhysicsSettings>()
                .is_some()
        );
        assert!(
            app.world()
                .get_resource::<runtime_physics::PhysicsWorld>()
                .is_some()
        );
    }

    #[test]
    fn the_client_can_turn_on_interpolation() {
        let mut app = App::new();
        app.add_plugins(RuntimeCorePlugins.set(PhysicsPlugin { interpolate: true }));
        assert!(
            app.world()
                .get_resource::<runtime_physics::PhysicsWorld>()
                .is_some()
        );
    }
}
