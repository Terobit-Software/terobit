use bevy::{
    app::{PluginGroup, PluginGroupBuilder},
    gilrs::GilrsPlugin,
    input::InputPlugin,
    input_focus::{InputDispatchPlugin, InputFocusPlugin},
};

/// bevy's input plugins, as the runtime uses them
pub struct RuntimeInputPlugins;

impl PluginGroup for RuntimeInputPlugins {
    fn build(self) -> PluginGroupBuilder {
        PluginGroupBuilder::start::<Self>()
            .add(InputPlugin)
            .add(InputFocusPlugin)
            .add(InputDispatchPlugin)
            .add(GilrsPlugin)
    }
}
