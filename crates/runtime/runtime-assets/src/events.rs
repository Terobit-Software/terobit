use std::path::PathBuf;

use bevy::{
    ecs::system::ResMut,
    prelude::{Commands, Event, On},
};
use runtime_assets_dir::{
    types::{AssetHandle, ManifestLoadInfoV1, ManifestSideV1, ManifestV1, SourceManifestV1},
    PackRegistry,
};

#[derive(Event)]
/// An event to request a loading of a pack from a path. If it is a directory,
/// it builds it, then runs off raw files. Packs are loaded and read normally.
pub struct LoadPackFromPathEvent {
    /// The path requested.
    pub path: PathBuf,
}

pub fn requested_load_pack_from_path(
    event: On<LoadPackFromPathEvent>,
    mut registry: ResMut<PackRegistry>,
    mut commands: Commands,
) {
    let path = &event.path;
    tracing::info!(
        "LoadPackFromPath event recieved, attempting to load pack at path {}",
        path.display()
    );

    if !path.exists() {
        tracing::error!("Pack or dev directory does not exist at {}", path.display());
        return;
    }

    let is_test_dir = path.is_dir();

    if is_test_dir {
        let source = SourceManifestV1::from_absolute_path(
            &path.join("manifest.toml"),
            ManifestLoadInfoV1 {
                side: ManifestSideV1::Client,
            },
        );
        match source {
            Ok(v) => {
                let namespace = v.toml.package.namespace.clone();
                let modules = v.list_modules();
                match registry.insert_entry(v) {
                    Ok(()) => commands.trigger(PackSuccessfullyLoadedEvent { namespace, modules }),
                    Err(e) => tracing::error!("{}", snafu::Report::from_error(e)),
                }
            }
            Err(v) => {
                tracing::error!("{}", snafu::Report::from_error(v));
            }
        }
    }
}

#[derive(Event)]
/// A new pack or source was successfully loaded.
pub struct PackSuccessfullyLoadedEvent {
    /// Namespace this pack or source reserves.
    pub namespace: String,

    /// Modules which this pack contains.
    pub modules: Vec<AssetHandle>,
}
