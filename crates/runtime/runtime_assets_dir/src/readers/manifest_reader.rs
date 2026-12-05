use std::{
    fs,
    path::{Path, PathBuf},
};

use snafu::{ResultExt, Snafu};

use crate::{types::SourceManifestV1, TomlManifestSideV1, TomlManifestV1};

#[derive(Debug, Snafu)]
pub enum TomlError {
    #[snafu(display("Could not read manifest file at {}", path.display()))]
    ReadConfig {
        source: std::io::Error,
        path: PathBuf,
    },

    #[snafu(display("Could not parse manifest file at {}", path.display()))]
    ParseFailure {
        source: toml::de::Error,
        path: PathBuf,
    },
}

impl TomlManifestV1 {
    /// Takes an absolute path and reads it into [`TomlManifestV1`].
    pub fn from_path(absolute_path: &Path) -> Result<Self, TomlError> {
        let contents = fs::read_to_string(absolute_path).context(ReadConfigSnafu {
            path: absolute_path.to_path_buf(),
        })?;

        tracing::info!("Read a toml manifest from its manifest.toml file.");

        let manifest: Self = toml::from_str(&contents).context(ParseFailureSnafu {
            path: absolute_path.to_path_buf(),
        })?;

        tracing::info!("Successfully parsed the manifest.toml.");

        Ok(manifest)
    }
}
