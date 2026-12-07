//! Sandbox

use bevy::prelude::Plugin;

/// Plugin for handling sandboxing of modules. Must be added AFTER
/// `RuntimeAssetsPlugin` and `RuntimeCorePlugins`.
pub struct RuntimeSandboxPlugin;

impl Plugin for RuntimeSandboxPlugin {
    fn build(&self, app: &mut bevy::app::App) {
        tracing::info!("RuntimeSandboxPlugin added");
    }
}
