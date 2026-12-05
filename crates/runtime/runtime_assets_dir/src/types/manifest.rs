//! Contains type definitions for the `manifest.toml` of a workspace source.
//! See [`runtime_assets_pack::types::ManifestV1`] for the binary counterpart.

use std::{collections::HashMap, path::PathBuf};

use serde::Deserialize;

/// The TOML definition of a manifest. Derived from a `manifest.toml` NOT a
/// `.tbpk` manifest section.
#[derive(Debug, Deserialize)]
pub struct TomlManifestV1 {
    /// The [package] section.
    pub package: TomlManifestPackageV1,
    /// The [client] section.
    pub client: TomlManifestClientV1,
    /// The [server] section.
    pub server: TomlManifestServerV1,
}

/// The [package] definition of TomlManifestV1.
#[derive(Debug, Deserialize)]
pub struct TomlManifestPackageV1 {
    /// Maps directly to [`ManifestV1::realm_id`](runtime_assets_pack::types::ManifestV1::realm_id).
    pub realm_id: u64,
    /// Maps directly to [`ManifestV1::pack_version`](runtime_assets_pack::types::ManifestV1::pack_version).
    pub version: u64,
    /// Maps directly to [`ManifestV1::access`](runtime_assets_pack::types::ManifestV1::access).
    /// Use [`AccessLevelV1::from_str`] to convert it to the neccessary type
    /// for [`ManifestV1::access`](runtime_assets_pack::types::ManifestV1::access).
    pub access: AccessLevelV1,
    /// The namespace of the realm for its handles, eg.
    /// `namespace:path/to/handle`
    pub namespace: String,
}

/// The level of access for a specific package.
#[derive(Debug, Deserialize)]
pub enum AccessLevelV1 {
    /// Free access
    Free = 0,
    /// Paid, needs a license
    Licensed = 1,
}

impl AccessLevelV1 {
    /// Converts a `&str` to an `AccessLevelV1`.
    ///
    /// "licensed" or "restricted" -> `Licensed`
    /// "free" or anything else -> `Free`
    pub fn from_str(value: &str) -> Self {
        match value {
            "licensed" => Self::Licensed,
            "restricted" => Self::Licensed,

            "free" => Self::Free,
            _ => Self::Free, // catch all, default to free
        }
    }
}

/// The definition for a module on a side of the manifest.
#[derive(Debug, Deserialize)]
pub struct TomlManifestModuleV1 {
    pub path: PathBuf,
}

/// The definition for a module on a side of the manifest.
#[derive(Debug, Deserialize)]
pub struct TomlManifestAssetV1 {
    pub path: PathBuf,
}

/// The [client] definition of TomlManifestV1.
#[derive(Debug, Deserialize)]
pub struct TomlManifestClientV1 {
    /// The modules that are apart of the client.
    pub modules: HashMap<String, TomlManifestModuleV1>,
    /// The assets that are apart of the client.
    pub assets: HashMap<String, TomlManifestAssetV1>,
}

/// The [server] definition of TomlManifestV1.
#[derive(Debug, Deserialize)]
pub struct TomlManifestServerV1 {
    /// The modules that are apart of the server.
    pub modules: HashMap<String, TomlManifestModuleV1>,
    /// The assets that are apart of the server.
    pub assets: HashMap<String, TomlManifestAssetV1>,
}
