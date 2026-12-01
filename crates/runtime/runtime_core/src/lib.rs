//! The bevy plugins the runtime is built from, and the stages module code
//! runs in.

use bevy::{
    app::{
        App, FixedUpdate, PanicHandlerPlugin, Plugin, PluginGroup, PluginGroupBuilder,
        TaskPoolPlugin, TerminalCtrlCHandlerPlugin,
    },
    asset::AssetPlugin,
    diagnostic::{DiagnosticsPlugin, FrameCountPlugin},
    ecs::schedule::IntoScheduleConfigs,
    state::app::StatesPlugin,
    time::TimePlugin,
    transform::TransformPlugin,
};
use runtime_assets::RuntimePackReaderPlugin;
pub use runtime_physics::PhysicsPlugin;
use runtime_physics::PhysicsSystems;
use runtime_run_flags::RuntimeRunFlagsPlugin;
use runtime_sandbox::{RuntimeSandboxPlugin, SandboxSystems};

#[cfg(test)]
mod stage_tests;

#[cfg(test)]
mod determinism_tests;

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

/// every plugin group the runtime needs, client or server
pub struct RuntimeCorePlugins;

/// orders the module physics stages around the physics step, once per tick in
/// `FixedUpdate`: pre-physics (with its command apply), `SyncIn`, the step,
/// `SyncOut`, post-physics.
///
/// it lives here, where both plugins meet, so `runtime_sandbox` and
/// `runtime_physics` never depend on each other
pub struct RuntimeStageOrderPlugin;

impl Plugin for RuntimeStageOrderPlugin {
    fn build(&self, app: &mut App) {
        app.configure_sets(
            FixedUpdate,
            (
                SandboxSystems::PrePhysics.before(PhysicsSystems::SyncIn),
                SandboxSystems::PostPhysics.after(PhysicsSystems::SyncOut),
            ),
        );
    }
}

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
            // puts the module physics stages around the physics step
            .add(RuntimeStageOrderPlugin)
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
