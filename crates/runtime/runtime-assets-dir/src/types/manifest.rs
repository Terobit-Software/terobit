//! Contains type definitions for the `manifest.toml` of a workspace source.
//! See [`runtime_assets_pack::types::ManifestV1`] for the binary counterpart.

use std::path::PathBuf;

use snafu::{OptionExt, ResultExt};
use which::Path;

use crate::{
    compiler::build_side_modules,
    types::{AssetHandle, ManifestV1},
    AccessLevelV1, TomlManifestSideV1, TomlManifestV1,
};

/// A manifest that reads directly from source, not packaged.
#[derive(Debug)]
pub struct SourceManifestV1 {
    /// The side this manifest represents.
    pub side: ManifestSideV1,
    /// The underlying `manifest.toml` that has been parsed.
    pub toml: TomlManifestV1,
    /// The root path of the manifest, the folder the `manifest.toml` lives in.
    pub root: PathBuf,
}

/// The side that this manifest is for.
#[derive(Debug)]
pub enum ManifestSideV1 {
    Client = 0,
    Server = 1,
}

impl SourceManifestV1 {
    #[must_use]
    pub const fn get_side_ref(&self) -> &TomlManifestSideV1 {
        match self.side {
            ManifestSideV1::Client => &self.toml.client,
            ManifestSideV1::Server => &self.toml.server,
        }
    }
}

impl ManifestV1 for SourceManifestV1 {
    fn access_level(&self) -> &AccessLevelV1 {
        &AccessLevelV1::Free
    }

    fn get_request(&self) -> super::ManifestRequestV1 {
        super::ManifestRequestV1 {
            namespace: self.toml.package.namespace.clone(),
        }
    }

    fn list_assets(&self) -> Vec<super::AssetHandle> {
        self.get_side_ref()
            .assets
            .keys()
            .map(|v| AssetHandle::from(self.toml.package.namespace.clone() + ":" + v.as_str()))
            .collect::<Vec<AssetHandle>>()
    }

    fn list_modules(&self) -> Vec<AssetHandle> {
        self.get_side_ref()
            .modules
            .keys()
            .map(|v| AssetHandle::from(self.toml.package.namespace.clone() + ":" + v.as_str()))
            .collect::<Vec<AssetHandle>>()
    }

    fn represents(&self) -> &ManifestSideV1 {
        &self.side
    }

    fn manifest_type(&self) -> &super::ManifestTypeV1 {
        &super::ManifestTypeV1::Source
    }

    fn resolve_handle(&self, handle: &AssetHandle) -> Option<&std::path::Path> {
        let id = handle.handle();

        if let Some(module) = self.get_side_ref().modules.get(id) {
            return Some(&module.path);
        }

        if let Some(asset) = self.get_side_ref().assets.get(id) {
            return Some(&asset.path);
        }

        None
    }

    fn resolve_path(&self, path: &std::path::Path) -> Option<Vec<u8>> {
        let true_path = self.root.clone().join(path);

        if true_path.is_file() {
            return std::fs::read(&true_path).ok();
        }

        if true_path.is_dir() {
            let mod_path = true_path.join("module.wasm");
            return std::fs::read(&mod_path).ok();
        }

        return None;
    }

    fn from_absolute_path(
        path: &std::path::Path,
        info: super::ManifestLoadInfoV1,
    ) -> Result<Self, super::ManifestLoadError>
    where
        Self: Sized,
    {
        let v = Self {
            side: info.side,
            toml: TomlManifestV1::from_path(path).context(super::SourceManifestSnafu {
                path: path.to_path_buf(),
            })?,
            root: path
                .parent()
                .context(super::NoParentDirectorySnafu {
                    path: path.to_path_buf(),
                })?
                .to_path_buf(),
        };

        tracing::info!(
            "Loaded a new SourceManifest from an absolute path of `{}`",
            path.display()
        );

        for res in build_side_modules(&v) {
            res.context(super::SourcePrepFailureSnafu {
                path: path.to_path_buf(),
            })?;
        }

        Ok(v)
    }
}
