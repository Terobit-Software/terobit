//! Contains type definitions for the versions of the `ManifestV*`. Across the
//! board, there is only V1 versions because this engine is in very early
//! development, so versions past 1 do not make sense yet.
//!
//! Defined as a `.tbmn` file in binary, or in toml as a `manifest.toml` for workspace source.

/// The manifest for a realm's data and information.
pub struct ManifestV1 {
    /// The version of the manifest type is first. Statically `1` for this manifest.
    pub type_version: u16,
    /// The id of the realm that this manifest belongs to.
    pub realm_id: u64,
    /// The version of this package.
    pub pack_version: u64,
    /// The access type of this package. Either `Free` or `Licensed`.
    pub access: AccessLevel,
}

/// The level of access for a specific package.
pub enum AccessLevel {
    Free = 0,
    Licensed = 1,
}
