use std::sync::{Arc, PoisonError, RwLock};

use bevy::ecs::resource::Resource;

use crate::{
    pack::AssetHandle,
    registry::{PackFileError, TbpkSource},
};

/// the loaded pack, shared by `PackAssets`, the `pack://` asset source and the
/// module loader. cheap to clone, every clone sees the same pack
#[derive(Resource, Clone, Default)]
pub struct PackRegistry(Arc<RwLock<Arc<TbpkSource>>>);

// the source is only ever replaced whole, so a panic can't leave it half
// written and a poisoned lock is safe to use
impl PackRegistry {
    /// replaces the loaded pack. reads already running finish on the old one,
    /// everything after sees only the new one
    pub fn set(&self, source: TbpkSource) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(source);
    }

    /// the pack loaded now. holding it keeps that pack readable even if it's
    /// replaced, and never blocks `set`
    pub fn source(&self) -> Arc<TbpkSource> {
        Arc::clone(&self.0.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// the loaded realm's physics settings, the defaults when nothing is
    /// loaded
    #[must_use]
    pub fn physics(&self) -> crate::pack::PhysicsV1 {
        self.source().physics()
    }

    /// the pack path of an asset
    pub fn resolve(&self, handle: &AssetHandle) -> Option<String> {
        self.source().resolve(handle).map(str::to_owned)
    }

    /// every module the loaded pack runs, sorted
    #[must_use]
    pub fn module_handles(&self) -> Vec<AssetHandle> {
        self.source().module_handles()
    }

    /// the pack path of a module
    pub fn resolve_module(&self, handle: &AssetHandle) -> Option<String> {
        self.source().resolve_module(handle).map(str::to_owned)
    }

    /// the whole file at pack path `path`. blocks: from async code, call it
    /// on a blocking thread
    ///
    /// # Errors
    ///
    /// Returns a [`PackFileError`] saying what failed.
    pub fn read(&self, path: &str) -> Result<Vec<u8>, PackFileError> {
        self.source().read(path)
    }

    /// the bytes of module `handle`. blocks like `read`
    ///
    /// # Errors
    ///
    /// Returns a [`PackFileError`] saying what failed.
    pub fn read_module(&self, handle: &AssetHandle) -> Result<Vec<u8>, PackFileError> {
        self.source().read_module(handle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn registry_and_archive_are_send_and_sync() {
        assert_send_sync::<PackRegistry>();
        assert_send_sync::<TbpkSource>();
        assert_send_sync::<crate::TbpkArchive>();
    }
}
