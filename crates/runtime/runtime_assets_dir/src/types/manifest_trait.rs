use std::path::Path;

use crate::types::{AccessLevelV1, AssetHandle};

/// A trait representing a binary or a source manifest, because they resolve
/// differently.
pub trait ManifestV1: Send + Sync {
    /// Gets the access level of the manifest.
    fn access_level(&self) -> AccessLevelV1;
    /// Gets the type of the manifest (source or packaged).
    fn manifest_type(&self) -> ManifestTypeV1;
    /// Resolves a handle to a path, if it exists.
    fn resolve_handle(&self, handle: &AssetHandle) -> Option<&Path>;
    /// Resolves a path to a source, if it exists.
    fn resolve_path(&self, path: &Path) -> Option<Vec<u8>>;
}

/// The type of the manifest.
pub enum ManifestTypeV1 {
    /// Read statically from a `.tbpk` file, verified on load.
    Packaged,
    /// Read live from a `manifest.toml`, not verified on load.
    Source,
}
