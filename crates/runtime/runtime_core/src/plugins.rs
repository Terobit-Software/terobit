//! Plugin groups every Bevy app in the runtime needs.

use bevy::{
    app::{PanicHandlerPlugin, PluginGroup, PluginGroupBuilder, TaskPoolPlugin},
    asset::AssetPlugin,
    diagnostic::{DiagnosticsPlugin, FrameCountPlugin},
    log::LogPlugin,
    time::TimePlugin,
    transform::TransformPlugin,
};

/// The plugins every Bevy app needs, with or without a window, audio,
/// rendering, etc.
///
/// Doesn't include a runner. Add `WinitPlugin` for a windowed app, or
/// `ScheduleRunnerPlugin` for a headless one.
pub struct RuntimeCorePlugins;

impl PluginGroup for RuntimeCorePlugins {
    fn build(self) -> PluginGroupBuilder {
        let group = PluginGroupBuilder::start::<Self>()
            .add(PanicHandlerPlugin)
            .add(LogPlugin::default())
            .add(TaskPoolPlugin::default())
            .add(FrameCountPlugin)
            .add(TimePlugin)
            .add(TransformPlugin)
            .add(DiagnosticsPlugin)
            .add(bevy::app::TerminalCtrlCHandlerPlugin);

        group.add(AssetPlugin::default())
    }
}
