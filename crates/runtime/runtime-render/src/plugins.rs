//! Plugin groups for rendering.

use bevy::{
    app::{PluginGroup, PluginGroupBuilder},
    camera::CameraPlugin,
    core_pipeline::CorePipelinePlugin,
    image::ImagePlugin,
    mesh::MeshPlugin,
    render::RenderPlugin,
};

/// The base Bevy rendering plugins: the renderer, images, meshes, cameras and
/// the core pipeline.
///
/// Doesn't include windowing, UI, sprites, PBR or any other specific renderer.
/// Needs `runtime_core::plugins::RuntimeCorePlugins` and
/// `runtime_assets::plugins::RuntimeAssetsPlugins` added first.
pub struct RuntimeRenderPlugins;

impl PluginGroup for RuntimeRenderPlugins {
    fn build(self) -> PluginGroupBuilder {
        let group = PluginGroupBuilder::start::<Self>()
            .add(RenderPlugin::default())
            // After `RenderPlugin`, so it knows the supported compressed texture formats.
            .add(ImagePlugin::default())
            .add(MeshPlugin)
            .add(CameraPlugin)
            .add(bevy::render::pipelined_rendering::PipelinedRenderingPlugin);

        group.add(CorePipelinePlugin)
    }
}
