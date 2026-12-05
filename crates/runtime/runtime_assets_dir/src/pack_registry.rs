//! Refer to [`PackRegistry`].

use crate::types::{AssetHandle, ManifestV1};
use bevy::prelude::Resource;
use snafu::Snafu;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

#[derive(Debug, Snafu)]
pub enum PackRegistryLoadError {
    #[snafu(display("Could not read manifest file at {}", path.display()))]
    Error { path: PathBuf },
}

/// Handles all currently registered packs and their locations.
#[derive(Resource, Default)]
pub struct PackRegistry {
    /// The full index of all registered packs. Format `<Namespace, Entry>`.
    index: HashMap<String, RegistryEntry>,
}

impl PackRegistry {
    /// Resolves an asset handle to a path, if the path exists.
    pub fn resolve_handle(&self, handle: &AssetHandle) -> Option<&Path> {
        let entry = self.index.get(handle.namespace())?;

        entry.source.resolve_handle(handle)
    }

    /// Resolves an asset handle to a path and the entry it came from, if the
    /// path and entry exist.
    pub fn resolve_handle_and_entry(
        &self,
        handle: &AssetHandle,
    ) -> Option<(&Path, &RegistryEntry)> {
        let entry = self.index.get(handle.namespace())?;

        let path = entry.source.resolve_handle(handle)?;

        Some((path, entry))
    }

    /// Resolves a handle to the entry it belongs to.
    pub fn resolve_entry(&self, handle: &AssetHandle) -> Option<&RegistryEntry> {
        self.index.get(handle.namespace())
    }

    /// Consumes a manifest and adds it to the registry.
    /// It immediately calls it and preps it through the manifest's `prep` method.
    /// This method fails if the `prep` method returns anything other than `Ok(())`.
    pub fn insert_entry(
        &mut self,
        entry: impl ManifestV1 + 'static,
    ) -> Result<(), PackRegistryLoadError> {
        let _ = entry;
        todo!("insert_entry is not implemented yet")
    }
}

/// One entry in a [`PackRegistry`].
pub struct RegistryEntry {
    /// The source. Known valid types here are `PackagedManifestV1` and
    /// `TomlManifestV1`.
    source: Box<dyn ManifestV1>,
}
