//! Checks what `RuntimeRenderPlugins` documents as included. Building the
//! renderer needs a GPU, so the group is inspected, not run.

#[cfg(test)]
mod tests {
    use bevy::{
        app::PluginGroup, camera::CameraPlugin, core_pipeline::CorePipelinePlugin,
        image::ImagePlugin, mesh::MeshPlugin, render::RenderPlugin, window::WindowPlugin,
    };
    use runtime_render::plugins::RuntimeRenderPlugins;

    #[test]
    fn has_every_documented_plugin() {
        let group = RuntimeRenderPlugins.build();
        assert!(group.contains::<RenderPlugin>());
        assert!(group.contains::<ImagePlugin>());
        assert!(group.contains::<MeshPlugin>());
        assert!(group.contains::<CameraPlugin>());
        assert!(group.contains::<CorePipelinePlugin>());
    }

    #[test]
    fn has_no_windowing() {
        assert!(!RuntimeRenderPlugins.build().contains::<WindowPlugin>());
    }
}
