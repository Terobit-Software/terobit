//! Refer to [`PackRegistry`].

use std::{
    collections::{hash_map::Entry, HashMap},
    path::Path,
};

use bevy::prelude::Resource;
use snafu::Snafu;

use crate::types::{AssetHandle, ManifestV1};

/// An error that occurred while inserting an entry into a [`PackRegistry`].
#[derive(Debug, Snafu)]
pub enum PackRegistryInsertError {
    /// Another pack already registered this namespace.
    #[snafu(display("The namespace `{}` is already registered by another pack", namespace))]
    NamespaceTaken {
        /// The namespace that was requested.
        namespace: String,
    },
}

/// Handles all currently registered packs and their locations.
#[derive(Resource, Default)]
pub struct PackRegistry {
    /// The full index of all registered packs. Format `<Namespace, Entry>`.
    index: HashMap<String, RegistryEntry>,
}

impl PackRegistry {
    /// Resolves an asset handle to a path, if the path exists.
    #[must_use]
    pub fn resolve_handle(&self, handle: &AssetHandle) -> Option<&Path> {
        let entry = self.index.get(handle.namespace())?;

        entry.source.resolve_handle(handle)
    }

    /// Resolves an asset handle to a path and the entry it came from, if the
    /// path and entry exist.
    #[must_use]
    pub fn resolve_handle_and_entry(
        &self,
        handle: &AssetHandle,
    ) -> Option<(&Path, &RegistryEntry)> {
        let entry = self.index.get(handle.namespace())?;

        let path = entry.source.resolve_handle(handle)?;

        Some((path, entry))
    }

    /// Resolves a handle to the entry it belongs to.
    #[must_use]
    pub fn resolve_entry(&self, handle: &AssetHandle) -> Option<&RegistryEntry> {
        self.index.get(handle.namespace())
    }

    /// Consumes a manifest and adds it to the registry.
    ///
    /// Fails if the namespace the manifest requests is already registered.
    pub fn insert_entry(
        &mut self,
        entry: impl ManifestV1 + 'static,
    ) -> Result<(), PackRegistryInsertError> {
        let namespace = entry.get_request().namespace;

        match self.index.entry(namespace) {
            Entry::Occupied(occupied) => NamespaceTakenSnafu {
                namespace: occupied.key().clone(),
            }
            .fail(),
            Entry::Vacant(vacant) => {
                vacant.insert(RegistryEntry {
                    source: Box::new(entry),
                });

                tracing::info!("Inserted a new pack registry entry.");

                Ok(())
            }
        }
    }
}

/// One entry in a [`PackRegistry`].
pub struct RegistryEntry {
    /// The source. Known valid types here are `PackagedManifestV1` and
    /// `TomlManifestV1`.
    pub source: Box<dyn ManifestV1>,
}
