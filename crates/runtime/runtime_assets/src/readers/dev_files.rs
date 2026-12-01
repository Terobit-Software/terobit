//! files of a dev directory, opened so a pack path can only ever reach a
//! regular file inside the directory.
//!
//! pack paths are already validated (no `..`, no absolute paths), but a
//! symlink inside the directory could still point anywhere: `meshes -> /etc`
//! would let `meshes/passwd` be packed, signed and served. `pkgen` stands in
//! for the platform's publish step, so an uploaded directory is hostile, and
//! nothing it holds may lead outside it. every component of the path is
//! checked with `symlink_metadata`, and the opened file must be the one that
//! was checked

use std::fs::{File, Metadata};
use std::io::Read;
use std::path::{Path, PathBuf};

use snafu::{ResultExt, Snafu, ensure};

use crate::pack::{PathError, validate_path};

/// a dev directory file that can't be opened safely
#[derive(Debug, Snafu)]
#[snafu(visibility(pub(crate)))]
pub enum DevFileError {
    /// `path` isn't a valid pack path
    #[snafu(display("`{path}` isn't a valid pack path"))]
    DevPath {
        /// the path involved
        path: String,
        /// the error underneath
        source: PathError,
    },

    /// failed to inspect `full_path`
    #[snafu(display("failed to inspect `{}`", full_path.display()))]
    Inspect {
        /// the file's full path on disk
        full_path: PathBuf,
        /// the error underneath
        source: std::io::Error,
    },

    /// `full_path` is a symlink. dev directories may not contain symlinks, they
    /// could lead outside the directory
    #[snafu(display(
        "`{}` is a symlink. dev directories may not contain symlinks, they could lead outside the directory",
        full_path.display()
    ))]
    Symlink {
        /// the file's full path on disk
        full_path: PathBuf,
    },

    /// `full_path` is in the path of `path` but isn't a directory
    #[snafu(display(
        "`{}` is in the path of `{path}` but isn't a directory",
        full_path.display()
    ))]
    NotADirectory {
        /// the path involved
        path: String,
        /// the file's full path on disk
        full_path: PathBuf,
    },

    /// `full_path` isn't a regular file (a directory, device, socket or pipe
    /// can't be packed)
    #[snafu(display(
        "`{}` isn't a regular file (a directory, device, socket or pipe can't be packed)",
        full_path.display()
    ))]
    NotAFile {
        /// the file's full path on disk
        full_path: PathBuf,
    },

    /// failed to open `full_path`
    #[snafu(display("failed to open `{}`", full_path.display()))]
    OpenDev {
        /// the file's full path on disk
        full_path: PathBuf,
        /// the error underneath
        source: std::io::Error,
    },

    /// `full_path` changed between being checked and being opened, refusing it
    #[snafu(display(
        "`{}` changed between being checked and being opened, refusing it",
        full_path.display()
    ))]
    Changed {
        /// the file's full path on disk
        full_path: PathBuf,
    },

    /// failed to read `full_path`
    #[snafu(display("failed to read `{}`", full_path.display()))]
    ReadDevFile {
        /// the file's full path on disk
        full_path: PathBuf,
        /// the error underneath
        source: std::io::Error,
    },
}

/// where `path` lives under `root`, once every component is checked: each is
/// a real directory or (the last) a regular file, and none is a symlink
///
/// # Errors
///
/// Returns a [`DevFileError`] saying what failed.
pub fn resolve(root: &Path, path: &str) -> Result<(PathBuf, Metadata), DevFileError> {
    validate_path(path).context(DevPathSnafu { path })?;
    let segments: Vec<&str> = path.split('/').collect();
    let mut full_path = root.to_path_buf();
    for (i, segment) in segments.iter().enumerate() {
        full_path.push(segment);
        let metadata = std::fs::symlink_metadata(&full_path).context(InspectSnafu {
            full_path: &full_path,
        })?;
        let kind = metadata.file_type();
        ensure!(
            !kind.is_symlink(),
            SymlinkSnafu {
                full_path: &full_path
            }
        );
        if i + 1 == segments.len() {
            ensure!(
                kind.is_file(),
                NotAFileSnafu {
                    full_path: &full_path
                }
            );
            return Ok((full_path, metadata));
        }
        ensure!(
            kind.is_dir(),
            NotADirectorySnafu {
                path,
                full_path: &full_path
            }
        );
    }
    // `validate_path` refuses an empty path, so the loop always returns
    NotAFileSnafu { full_path }.fail()
}

/// whether `opened` is the file `checked` described
fn same_file(checked: &Metadata, opened: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        checked.dev() == opened.dev() && checked.ino() == opened.ino()
    }
    #[cfg(not(unix))]
    {
        opened.is_file()
            && checked.len() == opened.len()
            && checked.modified().ok() == opened.modified().ok()
    }
}

/// opens the regular file `path` inside `root`
///
/// # Errors
///
/// Returns a [`DevFileError`] saying what failed.
pub fn open(root: &Path, path: &str) -> Result<(File, u64), DevFileError> {
    let (full_path, checked) = resolve(root, path)?;
    let file = File::open(&full_path).context(OpenDevSnafu {
        full_path: &full_path,
    })?;
    let opened = file.metadata().context(InspectSnafu {
        full_path: &full_path,
    })?;
    ensure!(same_file(&checked, &opened), ChangedSnafu { full_path });
    Ok((file, opened.len()))
}

/// the size of the regular file `path` inside `root`. only the writer needs it
///
/// # Errors
///
/// Returns a [`DevFileError`] saying what failed.
#[cfg(any(test, feature = "writer"))]
pub fn len(root: &Path, path: &str) -> Result<u64, DevFileError> {
    open(root, path).map(|(_, len)| len)
}

/// the whole regular file `path` inside `root`
///
/// # Errors
///
/// Returns a [`DevFileError`] saying what failed.
pub fn read(root: &Path, path: &str) -> Result<Vec<u8>, DevFileError> {
    let (mut file, len) = open(root, path)?;
    let full_path = root.join(path);
    let mut bytes = Vec::new();
    // `len` is only a hint, the file can still grow, `read_to_end` follows it
    let _ = bytes.try_reserve_exact(usize::try_from(len).unwrap_or(0));
    file.read_to_end(&mut bytes)
        .context(ReadDevFileSnafu { full_path })?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// a fresh folder in the temp dir, removed when dropped
    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("terobit_dev_files_{}_{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(path.join("root/meshes")).unwrap();
            std::fs::write(path.join("root/meshes/cube.obj"), b"v 0 0 0").unwrap();
            std::fs::write(path.join("secret.txt"), b"outside the dev directory").unwrap();
            Self(path)
        }

        fn root(&self) -> PathBuf {
            self.0.join("root")
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn reads_a_regular_file() {
        let dir = Dir::new("regular");
        assert_eq!(read(&dir.root(), "meshes/cube.obj").unwrap(), b"v 0 0 0");
        assert_eq!(len(&dir.root(), "meshes/cube.obj").unwrap(), 7);
    }

    #[test]
    fn refuses_invalid_pack_paths_before_touching_the_disk() {
        let dir = Dir::new("paths");
        for path in [
            "",
            "../secret.txt",
            "/etc/passwd",
            "meshes/../../secret.txt",
            "meshes//cube.obj",
            "Meshes/cube.obj",
            "meshes\\cube.obj",
            "meshes/./cube.obj",
            "meshes/cube.obj\0",
        ] {
            assert!(
                matches!(read(&dir.root(), path), Err(DevFileError::DevPath { .. })),
                "{path:?}"
            );
        }
    }

    #[test]
    fn missing_file_is_an_inspect_error() {
        let dir = Dir::new("missing");
        assert!(matches!(
            read(&dir.root(), "meshes/nope.obj"),
            Err(DevFileError::Inspect { .. })
        ));
        assert!(matches!(
            read(&dir.root(), "nope/cube.obj"),
            Err(DevFileError::Inspect { .. })
        ));
    }

    #[test]
    fn a_directory_isnt_a_file() {
        let dir = Dir::new("is_dir");
        assert!(matches!(
            read(&dir.root(), "meshes"),
            Err(DevFileError::NotAFile { .. })
        ));
    }

    #[test]
    fn a_file_in_the_middle_of_a_path_isnt_a_directory() {
        let dir = Dir::new("file_as_dir");
        assert!(matches!(
            read(&dir.root(), "meshes/cube.obj/inner"),
            Err(DevFileError::NotADirectory { .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_file_out_of_the_directory_is_refused() {
        let dir = Dir::new("link_file");
        std::os::unix::fs::symlink(dir.0.join("secret.txt"), dir.root().join("meshes/leak.obj"))
            .unwrap();
        let err = read(&dir.root(), "meshes/leak.obj");
        assert!(matches!(err, Err(DevFileError::Symlink { .. })), "{err:?}");
        assert!(matches!(
            len(&dir.root(), "meshes/leak.obj"),
            Err(DevFileError::Symlink { .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_directory_out_of_the_directory_is_refused() {
        let dir = Dir::new("link_dir");
        std::os::unix::fs::symlink(&dir.0, dir.root().join("up")).unwrap();
        let err = read(&dir.root(), "up/secret.txt");
        assert!(matches!(err, Err(DevFileError::Symlink { .. })), "{err:?}");
    }

    #[cfg(unix)]
    #[test]
    fn symlink_inside_the_directory_is_refused_too() {
        // even a link that stays inside could be retargeted later
        let dir = Dir::new("link_inside");
        std::os::unix::fs::symlink(
            dir.root().join("meshes/cube.obj"),
            dir.root().join("meshes/alias.obj"),
        )
        .unwrap();
        assert!(matches!(
            read(&dir.root(), "meshes/alias.obj"),
            Err(DevFileError::Symlink { .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_isnt_a_file() {
        let dir = Dir::new("fifo");
        let fifo = dir.root().join("meshes/pipe.obj");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status();
        if !made.is_ok_and(|s| s.success()) {
            return;
        }
        // opening a fifo for reading would block forever; it must be refused
        // before it's opened
        assert!(matches!(
            read(&dir.root(), "meshes/pipe.obj"),
            Err(DevFileError::NotAFile { .. })
        ));
    }

    #[test]
    fn empty_file_reads_empty() {
        let dir = Dir::new("empty");
        std::fs::write(dir.root().join("empty.txt"), b"").unwrap();
        assert_eq!(read(&dir.root(), "empty.txt").unwrap(), b"");
        assert_eq!(len(&dir.root(), "empty.txt").unwrap(), 0);
    }
}
