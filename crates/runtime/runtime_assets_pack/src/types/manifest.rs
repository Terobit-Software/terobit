//! Contains type definitions for the versions of the `ManifestV*`. Across the
//! board, there is only V1 versions because this engine is in very early
//! development, so versions past 1 do not make sense yet.
//!
//! Defined as a `.tbmn` file in binary, or in toml as a `manifest.toml` for
//! workspace source. The main difference between `manifest.toml` and `.tbmn` is
//! how the toml is defined for BOTH sides of the realm, while the latter is
//! solely for ONE side (eg. `Client` or `Server`).

/// The manifest for a realm's data and information.
pub struct ManifestV1 {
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
}

/// The level of access for a specific package.
pub enum AccessLevelV1 {
    Free = 0,
    Licensed = 1,
}

impl AccessLevelV1 {
    pub fn from_str(value: &str) -> Self {
        match value {
            "free" => Self::Free,
            "restricted" => Self::Licensed,
            "licensed" => Self::Licensed,
            _ => Self::Free, // catch all, default to free
        }
    }
}

/// The side that this manifest is for.
pub enum ManifestSideV1 {
    Client = 0,
    Server = 1,
}

/// The TOML definition of a manifest.
pub struct TomlManifestV1 {
    /// The [package] section.
    package: TomlManifestPackageV1,
}

/// The [package] definition of TomlManifestV1.
pub struct TomlManifestPackageV1 {
    /// Maps directly to [`ManifestV1::realm_id`].
    realm_id: u64,
    /// Maps directly to [`ManifestV1::pack_version`].
    version: u64,
    /// Maps directly to [`ManifestV1::access`]. Use [`AccessLevelV1::from_str`]
    /// to convert it to the neccessary type for [`ManifestV1::access`]
    access: AccessLevelV1,
}
