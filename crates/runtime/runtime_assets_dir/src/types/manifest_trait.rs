use std::path::Path;

use crate::{
    types::{AssetHandle, ManifestSideV1},
    AccessLevelV1,
};

/// A trait representing a binary or a source manifest, because they resolve
/// differently.
pub trait ManifestV1: Send + Sync {
    /// Gets the access level of the manifest.
    fn access_level(&self) -> &AccessLevelV1;
    /// Gets the type of the manifest (source or packaged).
    fn manifest_type(&self) -> &ManifestTypeV1;
    /// Resolves a handle to a path, if it exists.
    fn resolve_handle(&self, handle: &AssetHandle) -> Option<&Path>;
    /// Resolves a path to a source, if it exists.
    fn resolve_path(&self, path: &Path) -> Option<Vec<u8>>;
    /// Loads a manifest from an absolute path.
    fn from_absolute_path(path: &Path, info: ManifestLoadInfoV1) -> Result<Self, snafu::Whatever>
    where
        Self: Sized;
    /// Gets a [`ManifestRequestV1`] from the manifest.
    fn get_request(&self) -> ManifestRequestV1;
    /// Lists module handles for the side this manifest represents.
    fn list_modules(&self) -> Vec<AssetHandle>;
    /// Lists asset handles for the side this manifest represents.
    fn list_assets(&self) -> Vec<AssetHandle>;
    /// The side this manifest represents.
    fn represents(&self) -> &ManifestSideV1;
}

/// Gets the resources and reservations that this manifest requests.
/// (eg. a namespace)
pub struct ManifestRequestV1 {
    /// The namespace that this pack requests.
    pub namespace: String,
}

/// Information that the manifest may need while loading.
pub struct ManifestLoadInfoV1 {
    /// The side that this target loads.
    pub side: ManifestSideV1,
}

/// The type of the manifest.
pub enum ManifestTypeV1 {
    /// Read statically from a `.tbpk` file, verified on load.
    Packaged,
    /// Read live from a `manifest.toml`, not verified on load.
    Source,
}
