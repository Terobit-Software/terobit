use bevy::{
    animation::AnimationPlugin,
    app::{PluginGroup, PluginGroupBuilder},
};

/// bevy's animation plugins, as the runtime uses them
pub struct RuntimeAnimationPlugins;

impl PluginGroup for RuntimeAnimationPlugins {
    fn build(self) -> PluginGroupBuilder {
        PluginGroupBuilder::start::<Self>().add(AnimationPlugin)
    }
}
