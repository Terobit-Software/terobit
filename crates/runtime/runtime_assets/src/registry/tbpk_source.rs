use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use snafu::{OptionExt, ResultExt, Snafu};

use crate::pack::{AssetHandle, PhysicsV1, Target};
use crate::{ManifestSource, PackReadError, TbpkArchive};

/// a file the loaded pack couldn't give
#[derive(Debug, Snafu)]
#[snafu(visibility(pub(crate)))]
pub enum PackFileError {
    /// no pack is loaded, so `path` can't be read
    #[snafu(display("no pack is loaded, so `{path}` can't be read"))]
    NoPack {
        /// the path involved
        path: String,
    },

    /// the loaded pack has no file `path`
    #[snafu(display("the loaded pack has no file `{path}`"))]
    NotInPack {
        /// the path involved
        path: String,
    },

    /// the loaded pack declares no module `handle`
    #[snafu(display("the loaded pack declares no module `{handle}`"))]
    UnknownModule {
        /// the handle involved
        handle: AssetHandle,
    },

    /// failed to read dev directory file `path` at `full_path`
    #[snafu(display(
        "failed to read dev directory file `{path}` at `{}`",
        full_path.display()
    ))]
    ReadDev {
        /// the path involved
        path: String,
        /// the file's full path on disk
        full_path: PathBuf,
        /// the error underneath
        #[snafu(source(from(crate::DevFileError, Box::new)))]
        source: Box<crate::DevFileError>,
    },

    /// failed to read `path` from the pack
    #[snafu(display("failed to read `{path}` from the pack"))]
    ReadArchive {
        /// the path involved
        path: String,
        /// the error underneath
        #[snafu(source(from(PackReadError, Box::new)))]
        source: Box<PackReadError>,
    },
}

/// where a loaded pack's files come from
#[derive(Default)]
enum Backend {
    /// nothing loaded yet
    #[default]
    Empty,
    /// a dev directory read in place. only the files its manifest lists for
    /// this side can be read
    Dev {
        root: PathBuf,
        files: BTreeSet<String>,
    },
    /// an opened, checked `.tbpk`
    Archive(Arc<TbpkArchive>),
}

/// one side of a loaded pack: the assets and modules it declares and the files
/// it can read
#[derive(Default)]
pub struct TbpkSource {
    backend: Backend,
    /// asset id to pack path
    assets: HashMap<String, String>,
    /// module id to pack path
    modules: HashMap<String, String>,
    /// the realm's physics settings, the defaults when nothing is loaded
    physics: PhysicsV1,
}

impl TbpkSource {
    /// a dev directory read in place. like a built pack, it only has the shared
    /// entries and those of `target`
    pub fn dev(manifest: &ManifestSource, target: Target) -> Self {
        Self {
            backend: Backend::Dev {
                root: manifest.get_root().to_owned(),
                files: manifest
                    .paths_for(target)
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
            },
            assets: manifest
                .assets_for(target)
                .map(|(id, path)| (id.clone(), path.clone()))
                .collect(),
            modules: manifest
                .modules_for(target)
                .map(|(id, path)| (id.clone(), path.clone()))
                .collect(),
            physics: manifest.get_physics(),
        }
    }

    /// an opened `.tbpk`. it only holds one side, so every entry is used
    pub fn archive(archive: Arc<TbpkArchive>) -> Self {
        let manifest = archive.manifest();
        // `TbpkArchive::open` checked every file index is in range
        let path_of = |file: u32| {
            manifest
                .files
                .get(file as usize)
                .map(|entry| entry.path.clone())
        };
        let assets = manifest
            .assets
            .iter()
            .filter_map(|a| Some((a.id.clone(), path_of(a.file)?)))
            .collect();
        let modules = manifest
            .modules
            .iter()
            .filter_map(|m| Some((m.id.clone(), path_of(m.file)?)))
            .collect();
        // `TbpkArchive::open` checked the settings are in range
        let physics = manifest.physics;
        Self {
            backend: Backend::Archive(archive),
            assets,
            modules,
            physics,
        }
    }

    /// the realm's physics settings. checked when the pack or dev directory
    /// was read, the defaults when nothing is loaded
    #[must_use]
    pub const fn physics(&self) -> PhysicsV1 {
        self.physics
    }

    /// the pack path of an asset
    pub fn resolve(&self, handle: &AssetHandle) -> Option<&str> {
        self.assets.get(&handle.to_string()).map(String::as_str)
    }

    /// every module this side runs, sorted so they load in the same order every
    /// run
    #[must_use]
    pub fn module_handles(&self) -> Vec<AssetHandle> {
        let mut handles: Vec<AssetHandle> = self
            .modules
            .keys()
            .filter_map(|id| match id.parse() {
                Ok(handle) => Some(handle),
                // a dev manifest checks every id, an archive's manifest
                // doesn't have to hold valid ones
                Err(e) => {
                    tracing::error!(
                        "Skipping module id `{id}`, it isn't a valid handle: {}",
                        snafu::Report::from_error(&e)
                    );
                    None
                }
            })
            .collect();
        handles.sort();
        handles
    }

    /// the pack path of a module
    pub fn resolve_module(&self, handle: &AssetHandle) -> Option<&str> {
        self.modules.get(&handle.to_string()).map(String::as_str)
    }

    /// every file this side can read, as pack paths
    fn paths(&self) -> Box<dyn Iterator<Item = &str> + '_> {
        match &self.backend {
            Backend::Empty => Box::new(std::iter::empty()),
            Backend::Dev { files, .. } => Box::new(files.iter().map(String::as_str)),
            Backend::Archive(archive) => {
                Box::new(archive.manifest().files.iter().map(|f| f.path.as_str()))
            }
        }
    }

    /// whether `path` is one of this side's files
    #[must_use]
    pub fn contains(&self, path: &str) -> bool {
        match &self.backend {
            Backend::Empty => false,
            Backend::Dev { files, .. } => files.contains(path),
            Backend::Archive(archive) => archive
                .manifest()
                .files
                .binary_search_by(|f| f.path.as_str().cmp(path))
                .is_ok(),
        }
    }

    /// whether `dir` is a folder holding at least one of this side's files.
    /// `""` is the root
    #[must_use]
    pub fn is_directory(&self, dir: &str) -> bool {
        let prefix = dir_prefix(dir);
        self.paths()
            .any(|path| path.len() > prefix.len() && path.starts_with(&prefix))
    }

    /// the files and folders directly inside `dir`, as pack paths, sorted.
    /// `None` if `dir` isn't a folder
    #[must_use]
    pub fn read_directory(&self, dir: &str) -> Option<Vec<String>> {
        let prefix = dir_prefix(dir);
        let children: BTreeSet<String> = self
            .paths()
            .filter_map(|path| path.strip_prefix(prefix.as_str()))
            .filter(|rest| !rest.is_empty())
            .map(|rest| {
                let name = rest.split('/').next().unwrap_or(rest);
                format!("{prefix}{name}")
            })
            .collect();
        (!children.is_empty()).then(|| children.into_iter().collect())
    }

    /// the whole file at pack path `path`. blocks on disk reads, and for an
    /// archive on hashing and decompressing
    ///
    /// # Errors
    ///
    /// Returns a [`PackFileError`] saying what failed.
    pub fn read(&self, path: &str) -> Result<Vec<u8>, PackFileError> {
        match &self.backend {
            Backend::Empty => NoPackSnafu { path }.fail(),
            Backend::Dev { root, files } => {
                // only the files the manifest lists, so a path can't reach
                // anything else in or outside the directory
                snafu::ensure!(files.contains(path), NotInPackSnafu { path });
                // never follows a symlink out of the directory
                let full_path = root.join(path);
                crate::readers::dev_files::read(root, path)
                    .context(ReadDevSnafu { path, full_path })
            }
            Backend::Archive(archive) => {
                snafu::ensure!(self.contains(path), NotInPackSnafu { path });
                archive.read_file(path).context(ReadArchiveSnafu { path })
            }
        }
    }

    /// the bytes of module `handle`
    ///
    /// # Errors
    ///
    /// Returns a [`PackFileError`] saying what failed.
    pub fn read_module(&self, handle: &AssetHandle) -> Result<Vec<u8>, PackFileError> {
        let path = self.resolve_module(handle).context(UnknownModuleSnafu {
            handle: handle.clone(),
        })?;
        self.read(path)
    }
}

/// `dir` as a prefix that only matches paths inside it: `""` for the root,
/// `"a/b/"` for `"a/b"` or `"a/b/"`
fn dir_prefix(dir: &str) -> String {
    let dir = dir.trim_end_matches('/');
    if dir.is_empty() {
        String::new()
    } else {
        format!("{dir}/")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev_source(files: &[&str]) -> TbpkSource {
        TbpkSource {
            backend: Backend::Dev {
                root: std::env::temp_dir().join("terobit_never_read"),
                files: files.iter().map(std::string::ToString::to_string).collect(),
            },
            assets: HashMap::new(),
            modules: HashMap::new(),
            physics: PhysicsV1::default(),
        }
    }

    #[test]
    fn nothing_loaded_has_the_default_physics() {
        assert_eq!(TbpkSource::default().physics(), PhysicsV1::default());
    }

    #[test]
    fn empty_source_reads_nothing() {
        let source = TbpkSource::default();
        assert!(matches!(
            source.read("a.txt"),
            Err(PackFileError::NoPack { .. })
        ));
        assert!(!source.is_directory(""));
        assert_eq!(source.read_directory(""), None);
        let handle: AssetHandle = match "self:main".parse() {
            Ok(handle) => handle,
            Err(e) => panic!("{e}"),
        };
        assert!(matches!(
            source.read_module(&handle),
            Err(PackFileError::UnknownModule { .. })
        ));
    }

    #[test]
    fn dev_source_only_reads_listed_files() {
        let source = dev_source(&["a.txt"]);
        for path in ["b.txt", "../a.txt", "/etc/passwd", ""] {
            assert!(
                matches!(source.read(path), Err(PackFileError::NotInPack { .. })),
                "{path}"
            );
        }
    }

    #[test]
    fn directories_come_from_the_file_list() {
        let source = dev_source(&[
            "a.txt",
            "meshes/cube.obj",
            "meshes/lod/cube.obj",
            "x/y/z.bin",
        ]);
        assert!(source.is_directory(""));
        assert!(source.is_directory("meshes"));
        assert!(source.is_directory("meshes/"));
        assert!(source.is_directory("meshes/lod"));
        assert!(source.is_directory("x/y"));
        assert!(!source.is_directory("a.txt"));
        assert!(!source.is_directory("mesh"));
        assert!(!source.is_directory("meshes/cube.obj"));

        assert_eq!(
            source.read_directory(""),
            Some(vec!["a.txt".into(), "meshes".into(), "x".into()])
        );
        assert_eq!(
            source.read_directory("meshes"),
            Some(vec!["meshes/cube.obj".into(), "meshes/lod".into()])
        );
        assert_eq!(source.read_directory("nope"), None);
        assert_eq!(source.read_directory("a.txt"), None);
    }

    #[test]
    fn odd_directory_names_never_reach_outside_the_file_list() {
        let source = dev_source(&["a.txt", "meshes/cube.obj"]);
        // `..` and friends are just prefixes no pack path has
        for dir in [
            "..",
            "../",
            "meshes/..",
            "meshes/../meshes",
            ".",
            "./meshes",
            "meshes/.",
            "\\",
            "meshes\\",
        ] {
            assert!(!source.is_directory(dir), "{dir:?}");
            assert_eq!(source.read_directory(dir), None, "{dir:?}");
        }
        // a leading or doubled slash isn't a different folder: trailing ones
        // are trimmed, anything else matches nothing
        assert_eq!(source.read_directory("/"), source.read_directory(""));
        assert_eq!(
            source.read_directory("meshes//"),
            source.read_directory("meshes")
        );
        assert_eq!(source.read_directory("/meshes"), None);
    }

    #[test]
    fn a_file_isnt_a_directory_even_with_a_slash() {
        let source = dev_source(&["a.txt", "meshes/cube.obj"]);
        for dir in ["a.txt", "a.txt/", "meshes/cube.obj/"] {
            assert!(!source.is_directory(dir), "{dir}");
        }
    }

    #[test]
    fn a_prefix_of_a_folder_name_isnt_that_folder() {
        let source = dev_source(&["meshes/cube.obj", "meshes2/x.obj", "mesh.obj"]);
        assert_eq!(
            source.read_directory("meshes"),
            Some(vec!["meshes/cube.obj".into()])
        );
        assert_eq!(source.read_directory("mesh"), None);
        assert!(!source.is_directory("mesh"));
    }

    #[test]
    fn hostile_read_paths_are_not_in_the_pack() {
        let source = dev_source(&["a.txt"]);
        for path in [
            "A.txt",
            "a.txt ",
            " a.txt",
            "a.txt\0",
            "./a.txt",
            "a.txt/",
            "/a.txt",
            "a.txt/..",
            "\u{ff41}.txt",
        ] {
            assert!(
                matches!(source.read(path), Err(PackFileError::NotInPack { .. })),
                "{path:?}"
            );
        }
    }

    #[test]
    fn unknown_or_odd_handles_resolve_to_nothing() {
        let mut source = dev_source(&["a.txt"]);
        source.assets.insert("self:a".into(), "a.txt".into());
        // the map is keyed by the handle's text; a handle can only ever be
        // made valid, so odd keys from an archive manifest are unreachable
        source.assets.insert("../a".into(), "a.txt".into());
        let handle: AssetHandle = "self:b".parse().unwrap();
        assert_eq!(source.resolve(&handle), None);
        let handle: AssetHandle = "self:a".parse().unwrap();
        assert_eq!(source.resolve(&handle), Some("a.txt"));
    }

    #[test]
    fn module_ids_that_arent_handles_are_skipped_not_fatal() {
        let mut source = dev_source(&["m.wasm"]);
        for id in [
            "self:b",
            "self:a",
            "not a handle",
            "",
            "self:Upper",
            "other:x",
        ] {
            source.modules.insert(id.into(), "m.wasm".into());
        }
        let handles: Vec<String> = source
            .module_handles()
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(handles, ["self:a", "self:b"]);
    }
}
