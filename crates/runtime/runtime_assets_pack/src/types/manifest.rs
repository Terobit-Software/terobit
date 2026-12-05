//! Contains type definitions for the versions of the `ManifestV*`. Across the
//! board, there is only V1 versions because this engine is in very early
//! development, so versions past 1 do not make sense yet.
//!
//! Defined as a `.tbmn` file in binary, or in toml as a `manifest.toml` for
//! workspace source. The main difference between `manifest.toml` and `.tbmn` is
//! how the toml is defined for BOTH sides of the realm, while the latter is
//! solely for ONE side (eg. `Client` or `Server`).

use runtime_assets_dir::types::AccessLevelV1;

/// The manifest for a realm's data and information.
#[derive(Debug)]
pub struct PackagedManifestV1 {
    /// The version of the manifest type is first. Statically `1` for this
    /// manifest.
    pub type_version: u16,
    /// The id of the realm that this manifest belongs to.
    pub realm_id: u64,
    /// The version of this package.
    pub pack_version: u64,
    /// The access type of this package. Either `Free` or `Licensed`.
    pub access: AccessLevelV1,
    /// The side that this manifest is made for. Either side should refuse the
    /// other.
    pub side: ManifestSideV1,
    /// The namespace of the realm, eg. `namespace:path/to/handle`.
    pub namespace: [u8],
}

/// The side that this manifest is for.
#[derive(Debug)]
pub enum ManifestSideV1 {
    Client = 0,
    Server = 1,
}
