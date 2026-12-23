//! Checks what `RuntimeWindowPlugins` documents as included. Running it needs
//! a display, so the group is inspected, not run.

#[cfg(test)]
mod tests {
    use bevy::{
        a11y::AccessibilityPlugin, app::PluginGroup, input::InputPlugin, window::WindowPlugin,
        winit::WinitPlugin,
    };
    use runtime_window::plugins::RuntimeWindowPlugins;

    #[test]
    fn has_every_documented_plugin() {
        let group = RuntimeWindowPlugins.build();
        assert!(group.contains::<InputPlugin>());
        assert!(group.contains::<WindowPlugin>());
        assert!(group.contains::<AccessibilityPlugin>());
        assert!(group.contains::<WinitPlugin>());
    }
}
