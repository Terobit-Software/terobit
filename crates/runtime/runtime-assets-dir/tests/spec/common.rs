//! Builds throwaway packs on disk for the tests.

use std::{
    fs,
    path::{Path, PathBuf},
};

use runtime_assets_dir::{
    types::{AssetHandle, ManifestSideV1, SourceManifestV1},
    TomlManifestV1,
};

/// A `build.py` that writes a `module.wasm` next to itself.
pub const BUILD_OK: &str = "\
from pathlib import Path
(Path(__file__).resolve().parent / 'module.wasm').write_bytes(b'built')
";

/// A manifest with one module and one asset per side.
pub const TWO_SIDES: &str = r#"
[package]
realm_id = 7
version = 3
access = "free"
namespace = "basic"

[client.modules]
mod1 = { path = "modules/mod1" }
[server.modules]
mod2 = { path = "modules/mod2" }

[client.assets]
asset1 = { path = "assets/one.txt" }
[server.assets]
asset2 = { path = "assets/two.txt" }
"#;

/// A pack directory under cargo's test tmpdir.
pub struct PackDir {
    pub root: PathBuf,
}

impl PackDir {
    /// Creates an empty directory. `name` must be unique to the test.
    pub fn new(name: &str) -> Self {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        if root.exists() {
            fs::remove_dir_all(&root).unwrap();
        }
        fs::create_dir_all(&root).unwrap();
        Self { root }
    }

    /// Writes a file, creating its parent directories.
    pub fn file(self, relative: &str, contents: impl AsRef<[u8]>) -> Self {
        let path = self.root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
        self
    }

    pub fn manifest_path(&self) -> PathBuf {
        self.root.join("manifest.toml")
    }

    /// Parses `manifest.toml` without building any modules.
    pub fn source(&self, side: ManifestSideV1) -> SourceManifestV1 {
        SourceManifestV1 {
            side,
            toml: TomlManifestV1::from_path(&self.manifest_path()).unwrap(),
            root: self.root.clone(),
        }
    }
}

/// Handles as sorted text, since manifests don't promise an order.
pub fn sorted(handles: &[AssetHandle]) -> Vec<String> {
    let mut out: Vec<String> = handles.iter().map(ToString::to_string).collect();
    out.sort();
    out
}
