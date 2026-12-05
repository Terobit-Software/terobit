use std::path::{Path, PathBuf};

use snafu::Snafu;

use crate::{
    compiler::CompileError,
    readers::TomlError,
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
    fn from_absolute_path(path: &Path, info: ManifestLoadInfoV1) -> Result<Self, ManifestLoadError>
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

/// An error that occurred while loading a [`ManifestV1`].
#[derive(Debug, Snafu)]
#[snafu(visibility(pub(crate)))]
pub enum ManifestLoadError {
    /// A source `manifest.toml` could not be read or parsed.
    #[snafu(display("Could not load source manifest at `{}`", path.display()))]
    SourceManifest {
        /// The underlying TOML error.
        source: TomlError,
        /// The path of the manifest.
        path: PathBuf,
    },

    /// The manifest path has no parent directory to use as the source root.
    #[snafu(display("Manifest path `{}` has no parent directory", path.display()))]
    NoParentDirectory {
        /// The path of the manifest.
        path: PathBuf,
    },

    /// A manifest failed to prep for some reason.
    #[snafu(display("Could not prep manifest at `{}`", path.display()))]
    SourcePrepFailure {
        /// The underlying compile error.
        source: CompileError,
        /// The path of the manifest.
        path: PathBuf,
    },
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
