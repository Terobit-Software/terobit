//! Refer to [`PackRegistry`].

use crate::types::{AssetHandle, VirtualManifestV1};
use bevy::prelude::Resource;
use std::collections::HashMap;

type Namespace = String;

/// Handles all currently registered packs and their locations.
#[derive(Resource, Default)]
pub struct PackRegistry {
    /// The full index of all registered packs.
    index: HashMap<Namespace, RegistryEntry>,
}

impl PackRegistry {
    pub fn resolve_handle_to_path(&self, handle: &AssetHandle) {}
}

/// One entry in a [`PackRegistry`].
#[derive(Debug)]
pub(crate) struct RegistryEntry {
    /// The asset handle of the entry.
    toml: VirtualManifestV1,
    /// The current state of the entry.
    state: RegistryEntryState,
}

/// The current state of the entry.
#[derive(Debug)]
pub(crate) enum RegistryEntryState {
    /// Just added to the registry, should not be accessed.
    WaitingForLoad,
}

impl Default for RegistryEntryState {
    fn default() -> Self {
        Self::WaitingForLoad
    }
}
