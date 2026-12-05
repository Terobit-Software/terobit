//! Contains type definitions for the `manifest.toml` of a workspace source.
//! See [`runtime_assets_pack::types::ManifestV1`] for the binary counterpart.

use snafu::ResultExt;

use crate::{
    readers::TomlError,
    types::{AssetHandle, ManifestRequestV1, ManifestV1},
    AccessLevelV1, TomlManifestSideV1, TomlManifestV1,
};

/// A manifest that reads directly from source, not packaged.
#[derive(Debug)]
pub struct SourceManifestV1 {
    /// The side this manifest represents.
    pub side: ManifestSideV1,
    /// The underlying `manifest.toml` that has been parsed.
    pub toml: TomlManifestV1,
}

/// The side that this manifest is for.
#[derive(Debug)]
pub enum ManifestSideV1 {
    Client = 0,
    Server = 1,
}

impl SourceManifestV1 {
    fn get_side_ref(&self) -> &TomlManifestSideV1 {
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
        todo!()
    }

    fn from_absolute_path(
        path: &std::path::Path,
        info: super::ManifestLoadInfoV1,
    ) -> Result<Self, snafu::Whatever>
    where
        Self: Sized,
    {
        Ok(Self {
            side: info.side,
            toml: TomlManifestV1::from_path(path).with_whatever_context(|_| {
                format!("Could not read manifest at `{}`", path.display())
            })?,
        })
    }
}
