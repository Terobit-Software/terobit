use bevy::{
    app::{PluginGroup, PluginGroupBuilder},
    picking::DefaultPickingPlugins,
};

/// bevy's picking plugins, as the runtime uses them
pub struct RuntimePickingPlugins;

impl PluginGroup for RuntimePickingPlugins {
    fn build(self) -> PluginGroupBuilder {
        PluginGroupBuilder::start::<Self>().add_group(DefaultPickingPlugins)
    }
}
