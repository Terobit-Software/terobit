//! Refer to [`PackRegistry`].

use std::collections::HashMap;

use bevy::prelude::Resource;
use runtime_assets_dir::types::AssetHandle;

type Namespace = String;

/// Handles all currently registered packs and their locations.
#[derive(Resource, Default)]
pub struct PackRegistry {
    /// The full index of all registered packs.
    index: HashMap<Namespace, RegistryEntry>,
}

/// One entry in a [`PackRegistry`].
#[derive(Debug)]
pub(crate) struct RegistryEntry {
    /// The asset handle of the entry.
    handle: AssetHandle,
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
