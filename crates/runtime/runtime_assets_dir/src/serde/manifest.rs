use serde::Deserialize;
use std::collections::HashMap;
use std::path::PathBuf;

/// The parsed version of `manifest.toml`.
#[derive(Debug, Deserialize)]
pub struct TomlManifestV1 {
    pub package: TomlManifestPackageV1,
    pub client: TomlManifestSideV1,
    pub server: TomlManifestSideV1,
}

/// The [client] definition of TomlManifestV1.
#[derive(Debug, Deserialize)]
pub struct TomlManifestSideV1 {
    /// The modules that are apart of the client.
    pub modules: HashMap<String, TomlManifestResourceV1>,
    /// The assets that are apart of the client.
    pub assets: HashMap<String, TomlManifestResourceV1>,
}

/// The definition for a module on a side of the manifest.
#[derive(Debug, Deserialize)]
pub struct TomlManifestResourceV1 {
    /// The relative path to the asset.
    /// Relative to the directory the `manifest.toml` lives in.
    pub path: PathBuf,
}

/// The [package] definition of TomlManifestV1.
#[derive(Debug, Deserialize)]
pub struct TomlManifestPackageV1 {
    pub realm_id: u64,
    pub version: u64,
    pub access: AccessLevelV1,
    pub namespace: String,
}
/// The level of access for a specific package.
#[derive(Debug, Deserialize)]
#[serde(from = "String")]
pub enum AccessLevelV1 {
    /// Free access
    Free = 0,
    /// Paid, needs a license
    Licensed = 1,
}

impl From<String> for AccessLevelV1 {
    fn from(value: String) -> Self {
        Self::from(value.as_str())
    }
}

impl From<&str> for AccessLevelV1 {
    fn from(value: &str) -> Self {
        match value {
            "licensed" => Self::Licensed,
            "restricted" => Self::Licensed,

            "free" => Self::Free,
            _ => Self::Free, // catch all, default to free
        }
    }
}
