use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use runtime_consts::pack::MODULE_EXTENSION;
use serde::Deserialize;
#[cfg(feature = "writer")]
use snafu::OptionExt;
use snafu::{ensure, ResultExt, Snafu};
use tracing::{debug, warn};

use crate::pack::{validate_path, Access, AssetHandle, HandleError, PathError, Target};
#[cfg(feature = "writer")]
use crate::pack::{AssetEntry, FileEntry, IndexRef, ManifestV1, ModuleEntry};

/// a realm's source `manifest.toml`, as a pack is built or a dev directory is
/// read from it
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestSource {
    realm_id: u64,
    owner_id: u64,
    pack_version: u32,
    access: Access,
    #[serde(default)]
    assets: BTreeMap<String, String>,
    #[serde(default, deserialize_with = "table")]
    client: SideAssets,
    #[serde(default, deserialize_with = "table")]
    server: SideAssets,
    /// directory the manifest was read from, asset paths are relative to it
    #[serde(skip)]
    root: PathBuf,
}

/// a toml table and nothing else. serde also builds a struct from an array,
/// taking fields in order, so without this `client = []` would load as an
/// empty table
fn table<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let table = toml::Table::deserialize(deserializer)?;
    toml::Value::Table(table)
        .try_into()
        .map_err(serde::de::Error::custom)
}

/// one side's assets and modules in the source manifest
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct SideAssets {
    #[serde(default)]
    // btree instead of hashmap for determinism in builds
    assets: BTreeMap<String, String>,
    #[serde(default)]
    modules: BTreeMap<String, String>,
}

/// a manifest.toml that couldn't be loaded
#[derive(Debug, Snafu)]
#[snafu(visibility(pub(crate)))]
pub enum ManifestLoadError {
    /// failed to read manifest file `path`
    #[snafu(display("failed to read manifest file `{}`", path.display()))]
    ReadFile {
        /// the path involved
        path: PathBuf,
        /// the error underneath
        source: std::io::Error,
    },

    /// manifest `path` isn't a regular file (a pipe, socket or device would
    /// block or never end)
    #[snafu(display(
        "manifest `{}` isn't a regular file (a pipe, socket or device would block or never end)",
        path.display()
    ))]
    NotAFile {
        /// the path involved
        path: PathBuf,
    },

    /// manifest `path` is not a valid manifest, check its toml syntax, field
    /// names and value types
    #[snafu(display(
        "manifest `{}` is not a valid manifest, check its toml syntax, field names and value types",
        path.display()
    ))]
    Parse {
        /// the path involved
        path: PathBuf,
        /// the error underneath
        source: toml::de::Error,
    },

    /// manifest `path` was parsed but failed validation
    #[snafu(display("manifest `{}` was parsed but failed validation", path.display()))]
    Invalid {
        /// the path involved
        path: PathBuf,
        /// the error underneath
        #[snafu(source(from(ManifestValidateError, Box::new)))]
        source: Box<ManifestValidateError>,
    },
}

/// a parsed manifest that breaks the manifest or conventions rules
#[derive(Debug, Snafu)]
#[snafu(visibility(pub(crate)))]
pub enum ManifestValidateError {
    /// `realm_id` is 0, but realm ids start at 1
    #[snafu(display("`realm_id` is 0, but realm ids start at 1"))]
    ZeroRealmId,

    /// `owner_id` is 0, but owner ids start at 1
    #[snafu(display("`owner_id` is 0, but owner ids start at 1"))]
    ZeroOwnerId,

    /// asset id `id` in \[`table`] is not a valid handle
    #[snafu(display("asset id `{id}` in [{table}] is not a valid handle"))]
    InvalidHandle {
        /// the table involved
        table: &'static str,
        /// the id involved
        id: String,
        /// the error underneath
        #[snafu(source(from(HandleError, Box::new)))]
        source: Box<HandleError>,
    },

    /// `id` in \[`table`] points to `path`, which is not a valid pack path
    #[snafu(display("`{id}` in [{table}] points to `{path}`, which is not a valid pack path"))]
    InvalidPath {
        /// the table involved
        table: &'static str,
        /// the id involved
        id: String,
        /// the path involved
        path: String,
        /// the error underneath
        #[snafu(source(from(PathError, Box::new)))]
        source: Box<PathError>,
    },

    /// `id` is declared in both the shared \[assets\] table and the side's own
    /// assets table; a handle can only be declared once per side
    #[snafu(display(
        "`{id}` is declared in both [assets] and [{}.assets], a handle can only be declared once per side",
        side_table(*target)
    ))]
    SharedAndSide {
        /// the id involved
        id: String,
        /// the side, client or server, being read or built
        target: Target,
    },

    /// `target` module `id` points to `path`, but modules must be
    /// `MODULE_EXTENSION` files
    #[snafu(display(
        "{target:?} module `{id}` points to `{path}`, but modules must be `{}` files",
        MODULE_EXTENSION
    ))]
    ModuleNotWasm {
        /// the id involved
        id: String,
        /// the path involved
        path: String,
        /// the side, client or server, being read or built
        target: Target,
    },
}

/// one side's manifest or file list couldn't be built from the source manifest
#[derive(Debug, Snafu)]
#[snafu(visibility(pub(crate)))]
pub enum ManifestSideError {
    /// failed to read the size of `target` file `pack_path` at `full_path`,
    /// check that it exists and is readable
    #[snafu(display(
        "failed to read the size of {target:?} file `{pack_path}` at `{}`, check that it exists and is readable",
        full_path.display()
    ))]
    FileMetadata {
        /// the side, client or server, being read or built
        target: Target,
        /// the file's path inside the pack
        pack_path: String,
        /// the file's full path on disk
        full_path: PathBuf,
        /// the error underneath
        #[snafu(source(from(crate::DevFileError, Box::new)))]
        source: Box<crate::DevFileError>,
    },

    /// `target` file `path` is referenced by an asset or module but missing
    /// from the sorted file list, this is a bug in the pack writer
    #[snafu(display(
        "{target:?} file `{path}` is referenced by an asset or module but missing from the sorted file list, this is a bug in the pack writer"
    ))]
    MissingFromFileList {
        /// the side, client or server, being read or built
        target: Target,
        /// the path involved
        path: String,
    },

    /// `target` side has `count` files, but a pack can index at most `u32::MAX`
    /// files
    #[snafu(display(
        "{target:?} side has {count} files, but a pack can index at most {} files",
        u32::MAX
    ))]
    TooManyFiles {
        /// the side, client or server, being read or built
        target: Target,
        /// the count given
        count: usize,
    },
}

/// the manifest table a side's assets and modules live under
const fn side_table(target: Target) -> &'static str {
    match target {
        Target::Client => "client",
        Target::Server => "server",
    }
}

impl ManifestSource {
    /// reads and checks the manifest at `path`
    ///
    /// # Errors
    ///
    /// Returns a [`ManifestLoadError`] if it can't be read or breaks a manifest
    /// rule.
    #[tracing::instrument(skip_all, fields(manifest = %path.display()))]
    pub fn from_path(path: &std::path::Path) -> Result<Self, ManifestLoadError> {
        // checked before reading: reading a fifo blocks until something
        // writes to it
        let kind = std::fs::metadata(path).context(ReadFileSnafu { path })?;
        ensure!(kind.is_file(), NotAFileSnafu { path });
        let text = std::fs::read_to_string(path).context(ReadFileSnafu { path })?;

        match path.canonicalize() {
            Ok(canon) => debug!("Read manifest at path: {}", canon.display()),
            Err(e) => warn!(
                "Read manifest at path {}, but couldn't canonicalize it ({e}), asset paths will be resolved relative to it as given",
                path.display()
            ),
        }

        let mut manifest = toml::from_str::<Self>(&text).context(ParseSnafu { path })?;

        debug!("Converted str source to manifest successfully");

        manifest.root = path.parent().map_or_default(Into::into);
        manifest.validate().context(InvalidSnafu { path })?;

        debug!(
            "Manifest is realm {}, owner {}, pack version {}, access {:?}",
            manifest.realm_id, manifest.owner_id, manifest.pack_version, manifest.access
        );
        debug!(
            "Manifest has {} shared assets, {} client assets, {} client modules, {} server assets, {} server modules",
            manifest.assets.len(),
            manifest.client.assets.len(),
            manifest.client.modules.len(),
            manifest.server.assets.len(),
            manifest.server.modules.len()
        );
        Ok(manifest)
    }

    /// ids are never 0, every handle and path follows the conventions doc, and
    /// each side follows the source.md rules
    fn validate(&self) -> Result<(), ManifestValidateError> {
        ensure!(self.realm_id != 0, ZeroRealmIdSnafu);
        ensure!(self.owner_id != 0, ZeroOwnerIdSnafu);

        for (table, entries) in [
            ("assets", &self.assets),
            ("client.assets", &self.client.assets),
            ("client.modules", &self.client.modules),
            ("server.assets", &self.server.assets),
            ("server.modules", &self.server.modules),
        ] {
            for (id, path) in entries {
                id.parse::<AssetHandle>()
                    .context(InvalidHandleSnafu { table, id })?;
                validate_path(path).context(InvalidPathSnafu { table, id, path })?;
            }
        }

        for target in [Target::Client, Target::Server] {
            let side = self.side(target);
            for id in side.assets.keys() {
                ensure!(
                    !self.assets.contains_key(id),
                    SharedAndSideSnafu { id, target }
                );
            }
            for (id, path) in &side.modules {
                ensure!(
                    path.ends_with(MODULE_EXTENSION),
                    ModuleNotWasmSnafu { id, path, target }
                );
            }
        }

        Ok(())
    }

    /// the realm's id
    #[must_use]
    pub const fn get_realm_id(&self) -> &u64 {
        &self.realm_id
    }

    /// the id of the user who owns the realm
    #[must_use]
    pub const fn get_owner_id(&self) -> &u64 {
        &self.owner_id
    }

    /// the version of this content, bumped on every publish
    #[must_use]
    pub const fn get_pack_version(&self) -> &u32 {
        &self.pack_version
    }

    /// assets both sides load, by id
    #[must_use]
    pub const fn get_assets(&self) -> &BTreeMap<String, String> {
        &self.assets
    }

    /// directory the manifest was read from, pack paths are relative to it
    #[must_use]
    pub fn get_root(&self) -> &Path {
        &self.root
    }

    const fn side(&self, target: Target) -> &SideAssets {
        match target {
            Target::Client => &self.client,
            Target::Server => &self.server,
        }
    }

    /// `(id, path)` of every asset one side can see: the shared ones, then that
    /// side's. the client and server namespaces are separate
    pub(crate) fn assets_for(&self, target: Target) -> impl Iterator<Item = (&String, &String)> {
        self.assets.iter().chain(&self.side(target).assets)
    }

    /// `(id, path)` of every module one side runs. modules are never shared
    pub fn modules_for(&self, target: Target) -> impl Iterator<Item = (&String, &String)> {
        self.side(target).modules.iter()
    }

    /// every path one side references, deduplicated and sorted in byte order
    pub(crate) fn paths_for(&self, target: Target) -> BTreeSet<&str> {
        self.assets_for(target)
            .chain(&self.side(target).modules)
            .map(|(_, path)| path.as_str())
            .collect()
    }

    #[cfg(feature = "writer")]
    /// one side's files: the shared assets plus that side's assets and modules,
    /// sorted by path in byte order, with sizes read from disk
    pub(crate) fn get_side_files(
        &self,
        target: Target,
    ) -> Result<Vec<FileEntry>, ManifestSideError> {
        let files = self
            .paths_for(target)
            .into_iter()
            .map(|path| {
                let full_path = self.root.join(path);
                let size = crate::readers::dev_files::len(&self.root, path).context(
                    FileMetadataSnafu {
                        target,
                        pack_path: path,
                        full_path: &full_path,
                    },
                )?;
                Ok(FileEntry {
                    path: path.to_owned(),
                    size,
                })
            })
            .collect::<Result<Vec<_>, ManifestSideError>>()?;

        for file in &files {
            debug!("{target:?} file `{}` is {} bytes", file.path, file.size);
        }
        debug!("{target:?} side has {} files", files.len());
        Ok(files)
    }

    #[cfg(feature = "writer")]
    /// one side's manifest. `files` must be that side's `get_side_files`, the
    /// list the index was chunked from
    pub(crate) fn get_v1_side(
        &self,
        target: Target,
        files: Vec<FileEntry>,
        index: IndexRef,
    ) -> Result<ManifestV1, ManifestSideError> {
        ensure!(
            u32::try_from(files.len()).is_ok(),
            TooManyFilesSnafu {
                target,
                count: files.len()
            }
        );

        let file_index = |path: &str| -> Result<u32, ManifestSideError> {
            let i = files
                .binary_search_by(|f| f.path.as_str().cmp(path))
                .ok()
                .context(MissingFromFileListSnafu { target, path })?;
            // fits, the file count was checked above
            Ok(crate::convert::u32_of(i))
        };

        let mut assets = self
            .assets_for(target)
            .map(|(id, path)| {
                Ok(AssetEntry {
                    id: id.clone(),
                    file: file_index(path)?,
                })
            })
            .collect::<Result<Vec<_>, ManifestSideError>>()?;
        assets.sort_by(|a, b| a.id.cmp(&b.id));

        let modules = self
            .side(target)
            .modules
            .iter()
            .map(|(id, path)| {
                Ok(ModuleEntry {
                    id: id.clone(),
                    file: file_index(path)?,
                })
            })
            .collect::<Result<Vec<_>, ManifestSideError>>()?;

        Ok(ManifestV1 {
            target,
            realm_id: self.realm_id,
            owner_id: self.owner_id,
            access: self.access,
            pack_version: self.pack_version,
            files,
            assets,
            modules,
            index,
        })
    }
}

#[cfg(test)]
mod struct_tests {
    use std::{
        fmt::Write as _,
        path::{Path, PathBuf},
    };

    use super::*;

    fn example_manifest() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../tests/examples/source_to_tbpk/basic1/manifest.toml")
    }

    fn parse(name: &str, text: &str) -> Result<ManifestSource, ManifestLoadError> {
        let path = std::env::temp_dir().join(format!(
            "terobit_manifest_{}_{}.toml",
            std::process::id(),
            name
        ));
        std::fs::write(&path, text).unwrap();
        let result = ManifestSource::from_path(&path);
        std::fs::remove_file(&path).unwrap();
        result
    }

    #[test]
    fn reads_example_manifest() {
        let manifest = ManifestSource::from_path(&example_manifest()).unwrap();

        assert_eq!(manifest.realm_id, 1);
        assert_eq!(manifest.owner_id, 1);
        assert_eq!(manifest.pack_version, 1);
        assert!(matches!(manifest.access, Access::Free));
        assert_eq!(
            manifest.assets.get("self:cube").map(String::as_str),
            Some("meshes/mesh.obj")
        );
        assert_eq!(
            manifest
                .assets
                .get("self:cube/material")
                .map(String::as_str),
            Some("meshes/mesh.mtl")
        );
        assert_eq!(manifest.assets.len(), 2);
        assert_eq!(
            manifest.client.assets.get("self:car").map(String::as_str),
            Some("images/car.gif")
        );
        assert_eq!(manifest.client.assets.len(), 1);
        assert_eq!(
            manifest.server.assets.get("self:music").map(String::as_str),
            Some("audio/music.mp3")
        );
        assert_eq!(manifest.server.assets.len(), 1);
    }

    #[test]
    fn rejects_invalid_handle_in_example_manifest() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../tests/examples/source_to_tbpk/basic1_should_fail/manifest.toml");

        let err = ManifestSource::from_path(&path).err().unwrap();
        assert!(
            matches!(&err, ManifestLoadError::Invalid { source, .. }
                if matches!(**source, ManifestValidateError::InvalidHandle { .. })),
            "{err:?}"
        );
        let report = snafu::Report::from_error(&err).to_string();
        assert!(report.contains("self:cube.material"), "{report}");
    }

    #[test]
    fn asset_tables_default_to_empty() {
        let manifest = parse(
            "minimal",
            "realm_id = 2\nowner_id = 3\npack_version = 4\naccess = \"licensed\"\n",
        )
        .unwrap();

        assert_eq!(manifest.realm_id, 2);
        assert_eq!(manifest.owner_id, 3);
        assert_eq!(manifest.pack_version, 4);
        assert!(matches!(manifest.access, Access::Licensed));
        assert!(manifest.assets.is_empty());
        assert!(manifest.client.assets.is_empty());
        assert!(manifest.server.assets.is_empty());
    }

    #[test]
    fn empty_side_table_is_accepted() {
        let manifest = parse(
            "empty_side",
            "realm_id = 1\nowner_id = 1\npack_version = 1\naccess = \"free\"\n[client]\n",
        )
        .unwrap();

        assert!(manifest.client.assets.is_empty());
    }

    #[test]
    fn rejects_unknown_top_level_field() {
        assert!(parse(
            "unknown_field",
            "realm_id = 1\nowner_id = 1\npack_version = 1\naccess = \"free\"\nextra = 1\n",
        )
        .is_err());
    }

    #[test]
    fn rejects_unknown_side_field() {
        assert!(
            parse(
                "unknown_side_field",
                "realm_id = 1\nowner_id = 1\npack_version = 1\naccess = \"free\"\n[client]\nextra = 1\n",
            )
            .is_err()
        );
    }

    #[test]
    fn rejects_unknown_access_level() {
        assert!(parse(
            "bad_access",
            "realm_id = 1\nowner_id = 1\npack_version = 1\naccess = \"paid\"\n",
        )
        .is_err());
    }

    #[test]
    fn access_level_is_lowercase_only() {
        assert!(parse(
            "uppercase_access",
            "realm_id = 1\nowner_id = 1\npack_version = 1\naccess = \"Free\"\n",
        )
        .is_err());
    }

    #[test]
    fn rejects_missing_required_field() {
        assert!(parse(
            "missing_field",
            "realm_id = 1\nowner_id = 1\naccess = \"free\"\n"
        )
        .is_err());
    }

    #[test]
    fn rejects_negative_id() {
        assert!(parse(
            "negative_id",
            "realm_id = -1\nowner_id = 1\npack_version = 1\naccess = \"free\"\n",
        )
        .is_err());
    }

    #[test]
    fn reads_modules() {
        let manifest = parse(
            "modules",
            "realm_id = 1\nowner_id = 1\npack_version = 1\naccess = \"free\"\n\
             [client.modules]\n\"self:main\" = \"modules/client.wasm\"\n\
             [server.modules]\n\"self:main\" = \"modules/server.wasm\"\n",
        )
        .unwrap();

        assert_eq!(
            manifest.client.modules.get("self:main").map(String::as_str),
            Some("modules/client.wasm")
        );
        assert_eq!(
            manifest.server.modules.get("self:main").map(String::as_str),
            Some("modules/server.wasm")
        );
    }

    #[test]
    fn rejects_zero_id() {
        assert!(parse(
            "zero_realm_id",
            "realm_id = 0\nowner_id = 1\npack_version = 1\naccess = \"free\"\n",
        )
        .is_err());
        assert!(parse(
            "zero_owner_id",
            "realm_id = 1\nowner_id = 0\npack_version = 1\naccess = \"free\"\n",
        )
        .is_err());
    }

    #[test]
    fn rejects_pack_version_over_u32() {
        assert!(parse(
            "big_pack_version",
            "realm_id = 1\nowner_id = 1\npack_version = 4294967296\naccess = \"free\"\n",
        )
        .is_err());
    }

    #[test]
    fn rejects_invalid_path() {
        for (name, table) in [
            ("bad_shared_path", "[assets]"),
            ("bad_client_path", "[client.assets]"),
            ("bad_server_module_path", "[server.modules]"),
        ] {
            let err = parse(
                name,
                &format!(
                    "realm_id = 1\nowner_id = 1\npack_version = 1\naccess = \"free\"\n\
                     {table}\n\"self:x\" = \"../outside.png\"\n"
                ),
            )
            .err()
            .expect("path should be rejected");
            let report = snafu::Report::from_error(&err).to_string();
            assert!(report.contains("../outside.png"), "{report}");
        }
    }

    #[test]
    fn rejects_invalid_toml() {
        assert!(matches!(
            parse("invalid_toml", "realm_id = \n"),
            Err(ManifestLoadError::Parse { .. })
        ));
    }

    #[test]
    fn missing_file_is_error() {
        let path = std::env::temp_dir().join("terobit_manifest_does_not_exist.toml");
        assert!(matches!(
            ManifestSource::from_path(&path),
            Err(ManifestLoadError::ReadFile { .. })
        ));
    }

    fn validate_error(name: &str, tables: &str) -> ManifestValidateError {
        let err = parse(
            name,
            &format!("realm_id = 1\nowner_id = 1\npack_version = 1\naccess = \"free\"\n{tables}"),
        )
        .err()
        .expect("manifest should be rejected");
        match err {
            ManifestLoadError::Invalid { source, .. } => *source,
            other => panic!("expected a validation error, got {other:?}"),
        }
    }

    #[test]
    fn rejects_asset_declared_shared_and_on_a_side() {
        let err = validate_error(
            "shared_and_side",
            "[assets]\n\"self:x\" = \"a.png\"\n[client.assets]\n\"self:x\" = \"b.png\"\n",
        );
        assert!(
            matches!(
                err,
                ManifestValidateError::SharedAndSide {
                    target: Target::Client,
                    ..
                }
            ),
            "{err:?}"
        );
    }

    #[test]
    fn rejects_module_that_isnt_wasm() {
        let err = validate_error(
            "module_not_wasm",
            "[server.modules]\n\"self:main\" = \"modules/main.lua\"\n",
        );
        assert!(
            matches!(
                err,
                ManifestValidateError::ModuleNotWasm {
                    target: Target::Server,
                    ..
                }
            ),
            "{err:?}"
        );
    }

    const HEADER: &str = "realm_id = 1\nowner_id = 1\npack_version = 1\naccess = \"free\"\n";

    #[test]
    fn deeply_nested_toml_is_an_error_not_a_crash() {
        let n = 100_000;
        for (name, text) in [
            (
                "deep_arrays",
                format!("realm_id = {}{}\n", "[".repeat(n), "]".repeat(n)),
            ),
            (
                "deep_tables",
                format!("realm_id = {}1{}\n", "{a=".repeat(n), "}".repeat(n)),
            ),
            ("deep_dotted", format!("a{} = 1\n", ".a".repeat(n))),
        ] {
            assert!(
                matches!(parse(name, &text), Err(ManifestLoadError::Parse { .. })),
                "{name}"
            );
        }
    }

    #[test]
    fn duplicate_keys_are_a_parse_error() {
        for (name, text) in [
            ("dup_field", format!("{HEADER}realm_id = 2\n")),
            (
                "dup_asset",
                format!("{HEADER}[assets]\n\"self:a\" = \"a.png\"\n\"self:a\" = \"b.png\"\n"),
            ),
            ("dup_table", format!("{HEADER}[assets]\n[assets]\n")),
        ] {
            assert!(
                matches!(parse(name, &text), Err(ManifestLoadError::Parse { .. })),
                "{name}"
            );
        }
    }

    #[test]
    fn wrong_value_types_are_a_parse_error() {
        for (name, text) in [
            (
                "float_id",
                "realm_id = 1.0\nowner_id = 1\npack_version = 1\naccess = \"free\"\n",
            ),
            (
                "string_id",
                "realm_id = \"1\"\nowner_id = 1\npack_version = 1\naccess = \"free\"\n",
            ),
            (
                "bool_access",
                "realm_id = 1\nowner_id = 1\npack_version = 1\naccess = true\n",
            ),
            (
                "overflow_id",
                "realm_id = 18446744073709551616\nowner_id = 1\npack_version = 1\naccess = \"free\"\n",
            ),
            (
                "assets_array",
                "realm_id = 1\nowner_id = 1\npack_version = 1\naccess = \"free\"\nassets = []\n",
            ),
            (
                "path_not_string",
                "realm_id = 1\nowner_id = 1\npack_version = 1\naccess = \"free\"\n[assets]\n\"self:a\" = 1\n",
            ),
            (
                "nested_path",
                "realm_id = 1\nowner_id = 1\npack_version = 1\naccess = \"free\"\n[assets]\n\"self:a\" = { path = \"a.png\" }\n",
            ),
        ] {
            assert!(
                matches!(parse(name, text), Err(ManifestLoadError::Parse { .. })),
                "{name}"
            );
        }
    }

    #[test]
    fn largest_ids_are_accepted() {
        let manifest = parse(
            "max_ids",
            "realm_id = 18446744073709551615\nowner_id = 18446744073709551615\npack_version = 4294967295\naccess = \"licensed\"\n",
        )
        .unwrap();
        assert_eq!(*manifest.get_realm_id(), u64::MAX);
        assert_eq!(*manifest.get_owner_id(), u64::MAX);
        assert_eq!(*manifest.get_pack_version(), u32::MAX);
    }

    #[test]
    fn line_endings_and_a_byte_order_mark() {
        let crlf = HEADER.replace('\n', "\r\n");
        assert!(parse("crlf", &crlf).is_ok());
        // a BOM is not valid toml at the start of a file for this parser, it
        // must be refused cleanly either way
        let _ = parse("bom", &format!("\u{feff}{HEADER}"));
    }

    #[test]
    fn manifest_that_isnt_utf8_is_a_read_error() {
        let path = std::env::temp_dir().join(format!(
            "terobit_manifest_{}_latin1.toml",
            std::process::id()
        ));
        std::fs::write(&path, b"realm_id = 1\n# caf\xe9\n").unwrap();
        let result = ManifestSource::from_path(&path);
        let _ = std::fs::remove_file(&path);
        assert!(matches!(result, Err(ManifestLoadError::ReadFile { .. })));
    }

    #[test]
    fn manifest_path_that_is_a_directory_isnt_a_file() {
        assert!(matches!(
            ManifestSource::from_path(&std::env::temp_dir()),
            Err(ManifestLoadError::NotAFile { .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn manifest_that_is_a_fifo_is_refused_without_blocking() {
        let path =
            std::env::temp_dir().join(format!("terobit_manifest_{}_fifo.toml", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let made = std::process::Command::new("mkfifo").arg(&path).status();
        if !made.is_ok_and(|s| s.success()) {
            return;
        }
        let result = ManifestSource::from_path(&path);
        let _ = std::fs::remove_file(&path);
        assert!(matches!(result, Err(ManifestLoadError::NotAFile { .. })));
    }

    #[test]
    fn every_table_checks_its_handles_and_paths() {
        for table in [
            "assets",
            "client.assets",
            "server.assets",
            "client.modules",
            "server.modules",
        ] {
            let bad_handle = validate_error(
                &format!("bad_handle_{table}"),
                &format!("[{table}]\n\"self:Bad\" = \"ok.wasm\"\n"),
            );
            assert!(
                matches!(&bad_handle, ManifestValidateError::InvalidHandle { table: t, .. } if *t == table),
                "{table}: {bad_handle:?}"
            );
            let bad_path = validate_error(
                &format!("bad_path_{table}"),
                &format!("[{table}]\n\"self:ok\" = \"../escape.wasm\"\n"),
            );
            assert!(
                matches!(&bad_path, ManifestValidateError::InvalidPath { table: t, .. } if *t == table),
                "{table}: {bad_path:?}"
            );
        }
    }

    #[test]
    fn hostile_paths_are_rejected_in_any_table() {
        for path in [
            "/etc/passwd",
            "../../secret",
            "C:/windows/system32",
            "c:/windows",
            "a\\..\\b",
            "\\\\server\\share",
            "con.png",
            "a/./b",
            "~/x",
            "%2e%2e/x",
            "a\u{0}b",
            "",
        ] {
            let text = format!("[assets]\n\"self:x\" = {}\n", toml_string(path));
            let err = validate_error(&format!("hostile_{}", path.len()), &text);
            assert!(
                matches!(err, ManifestValidateError::InvalidPath { .. }),
                "{path:?}: {err:?}"
            );
        }
    }

    /// `s` as a toml basic string, escaped
    fn toml_string(s: &str) -> String {
        let mut out = String::from("\"");
        for c in s.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                c if c.is_control() => {
                    let _ = write!(out, "\\u{:04x}", c as u32);
                }
                c => out.push(c),
            }
        }
        out.push('"');
        out
    }

    #[test]
    fn module_extension_is_exact_and_case_sensitive() {
        for path in ["m.WASM", "m.wasm.txt", "mwasm", "m.was"] {
            let text = format!("[client.modules]\n\"self:m\" = \"{path}\"\n");
            let err = validate_error(&format!("ext_{path}"), &text);
            assert!(
                matches!(
                    err,
                    ManifestValidateError::ModuleNotWasm { .. }
                        | ManifestValidateError::InvalidPath { .. }
                ),
                "{path}: {err:?}"
            );
        }
    }

    #[test]
    fn same_id_on_both_sides_is_fine_but_shared_and_side_isnt() {
        let ok = parse(
            "both_sides",
            &format!(
                "{HEADER}[client.assets]\n\"self:x\" = \"a.png\"\n[server.assets]\n\"self:x\" = \"b.png\"\n"
            ),
        );
        assert!(ok.is_ok());
        let err = validate_error(
            "shared_and_server",
            "[assets]\n\"self:x\" = \"a.png\"\n[server.assets]\n\"self:x\" = \"b.png\"\n",
        );
        assert!(matches!(
            err,
            ManifestValidateError::SharedAndSide {
                target: Target::Server,
                ..
            }
        ));
    }

    #[test]
    fn many_entries_load_and_paths_are_deduplicated() {
        let mut text = format!("{HEADER}[assets]\n");
        for i in 0..5_000 {
            // every other asset shares a file
            let _ = writeln!(text, "\"self:a{i}\" = \"files/f{}.bin\"", i / 2);
        }
        let manifest = parse("many", &text).unwrap();
        assert_eq!(manifest.assets_for(Target::Client).count(), 5_000);
        assert_eq!(manifest.paths_for(Target::Client).len(), 2_500);
    }

    #[test]
    fn module_paths_count_as_side_files_and_assets_do_not_cross_sides() {
        let manifest = parse(
            "sides",
            &format!(
                "{HEADER}[assets]\n\"self:s\" = \"shared.png\"\n[client.assets]\n\"self:c\" = \"c.png\"\n\
                 [client.modules]\n\"self:m\" = \"m.wasm\"\n[server.assets]\n\"self:v\" = \"v.png\"\n"
            ),
        )
        .unwrap();
        let client: Vec<&str> = manifest.paths_for(Target::Client).into_iter().collect();
        let server: Vec<&str> = manifest.paths_for(Target::Server).into_iter().collect();
        assert_eq!(client, ["c.png", "m.wasm", "shared.png"]);
        assert_eq!(server, ["shared.png", "v.png"]);
        assert_eq!(manifest.modules_for(Target::Server).count(), 0);
    }

    const HEAD: &str = "realm_id = 1\nowner_id = 1\npack_version = 1\naccess = \"free\"\n";

    #[test]
    fn side_tables_given_as_arrays_are_a_parse_error() {
        for (name, table) in [
            ("client_empty_array", "client = []\n"),
            ("server_empty_array", "server = []\n"),
            ("client_positional", "client = [{}, {}]\n"),
        ] {
            assert!(
                matches!(
                    parse(name, &format!("{HEAD}{table}")),
                    Err(ManifestLoadError::Parse { .. })
                ),
                "{name}"
            );
        }
    }
}
