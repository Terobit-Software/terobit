//! Contains type definitions for the versions of the `ManifestV*`. Across the
//! board, there is only V1 versions because this engine is in very early
//! development, so versions past 1 do not make sense yet.

/// The manifest for a realm's data and information.
pub struct ManifestV1 {
    /// The version is first. Statically 1 for this manifest.
    pub manifest_version: u16,
    /// The id of the realm that this manifest belongs to.
    pub realm_id: u64,
    /// The version of this package.
    pub pack_version: u64,
    /// The access type of this package. Either `Free` or `Licensed`.
    pub access: AccessLevel,
}

/// The level of access for a specific package.
pub enum AccessLevel {
    Free,
    Licensed,
}
