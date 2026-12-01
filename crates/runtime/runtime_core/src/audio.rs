use bevy::{
    app::{PluginGroup, PluginGroupBuilder},
    audio::AudioPlugin,
};

/// bevy's audio plugins, as the runtime uses them
pub struct RuntimeAudioPlugins;

impl PluginGroup for RuntimeAudioPlugins {
    fn build(self) -> PluginGroupBuilder {
        PluginGroupBuilder::start::<Self>().add(AudioPlugin::default())
    }
}
