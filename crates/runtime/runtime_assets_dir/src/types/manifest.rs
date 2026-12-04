//! Contains type definitions for the `manifest.toml` of a workspace source.
//! See [`runtime_assets_pack::types::ManifestV1`] for the binary counterpart.

use serde::Deserialize;

/// The TOML definition of a manifest.
#[derive(Debug, Deserialize)]
pub struct TomlManifestV1 {
    /// The [package] section.
    package: TomlManifestPackageV1,
}

/// The [package] definition of TomlManifestV1.
#[derive(Debug, Deserialize)]
pub struct TomlManifestPackageV1 {
    /// Maps directly to [`ManifestV1::realm_id`](runtime_assets_pack::types::ManifestV1::realm_id).
    realm_id: u64,
    /// Maps directly to [`ManifestV1::pack_version`](runtime_assets_pack::types::ManifestV1::pack_version).
    version: u64,
    /// Maps directly to [`ManifestV1::access`](runtime_assets_pack::types::ManifestV1::access).
    /// Use [`AccessLevelV1::from_str`] to convert it to the neccessary type
    /// for [`ManifestV1::access`](runtime_assets_pack::types::ManifestV1::access).
    access: AccessLevelV1,
    /// The namespace of the realm for its handles, eg. `namespace:path/to/handle`
    namespace: String,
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
            "free" => Self::Free,
            "licensed" => Self::Licensed,
            "restricted" => Self::Licensed,
            _ => Self::Free, // catch all, default to free
        }
    }
}
