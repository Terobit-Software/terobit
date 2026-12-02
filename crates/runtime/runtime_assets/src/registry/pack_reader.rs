use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use bevy::{
    asset::io::{AssetReader, AssetReaderError, PathStream, Reader, VecReader},
    tasks::futures_lite::stream,
};

use crate::registry::{PackFileError, PackRegistry};

/// the `pack://` asset source. its paths are pack paths, like `meshes/mesh.obj`
pub struct PackAssetReader(pub(crate) PackRegistry);

/// a pack path as the registry's `&str`. a path that isn't utf-8 can't be in
/// a pack
fn pack_path(path: &Path) -> Result<String, AssetReaderError> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| AssetReaderError::NotFound(path.into()))
}

impl AssetReader for PackAssetReader {
    async fn read<'a>(&'a self, path: &'a Path) -> Result<impl Reader + 'a, AssetReaderError> {
        let pack_path = pack_path(path)?;
        // the source, not the registry, so a pack swapped in mid read can't
        // mix two packs' bytes
        let source = self.0.source();
        // positional reads, hashing and decompressing block, so they run on a
        // blocking thread instead of one of Bevy's async executor threads
        let read = blocking::unblock(move || source.read(&pack_path)).await;
        match read {
            Ok(bytes) => Ok(VecReader::new(bytes)),
            Err(PackFileError::NoPack { .. } | PackFileError::NotInPack { .. }) => {
                Err(AssetReaderError::NotFound(path.into()))
            }
            Err(e) => {
                let report = snafu::Report::from_error(&e).to_string();
                tracing::error!("Failed to read pack asset `{}`: {report}", path.display());
                Err(AssetReaderError::Io(Arc::new(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    report,
                ))))
            }
        }
    }

    #[allow(
        clippy::unused_async_trait_impl,
        reason = "bevy's AssetReader trait is async"
    )]
    async fn read_meta<'a>(&'a self, path: &'a Path) -> Result<impl Reader + 'a, AssetReaderError> {
        Err::<VecReader, _>(AssetReaderError::NotFound(path.into())) // no .meta
                                                                     // files in
                                                                     // packs
    }

    #[allow(
        clippy::unused_async_trait_impl,
        reason = "bevy's AssetReader trait is async"
    )]
    async fn read_directory<'a>(
        &'a self,
        path: &'a Path,
    ) -> Result<Box<PathStream>, AssetReaderError> {
        let dir = pack_path(path)?;
        let children = self
            .0
            .source()
            .read_directory(&dir)
            .ok_or_else(|| AssetReaderError::NotFound(path.into()))?;
        let children: Vec<PathBuf> = children.into_iter().map(PathBuf::from).collect();
        Ok(Box::new(stream::iter(children)))
    }

    #[allow(
        clippy::unused_async_trait_impl,
        reason = "bevy's AssetReader trait is async"
    )]
    async fn is_directory<'a>(&'a self, path: &'a Path) -> Result<bool, AssetReaderError> {
        let pack_path = pack_path(path)?;
        let source = self.0.source();
        if source.is_directory(&pack_path) {
            Ok(true)
        } else if source.contains(&pack_path) {
            Ok(false)
        } else {
            Err(AssetReaderError::NotFound(path.into()))
        }
    }
}

#[cfg(test)]
mod tests {
    use bevy::tasks::block_on;

    use super::*;

    fn not_found<T>(result: &Result<T, AssetReaderError>) -> bool {
        matches!(result, Err(AssetReaderError::NotFound(_)))
    }

    #[test]
    fn an_empty_registry_finds_nothing() {
        let reader = PackAssetReader(PackRegistry::default());
        for path in ["", "a.txt", "meshes", "../x", "/"] {
            let path = Path::new(path);
            assert!(not_found(&block_on(reader.read(path))), "{path:?}");
            assert!(not_found(&block_on(reader.read_meta(path))), "{path:?}");
            assert!(
                not_found(&block_on(reader.read_directory(path))),
                "{path:?}"
            );
            assert!(not_found(&block_on(reader.is_directory(path))), "{path:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_path_that_isnt_utf8_is_not_found() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        let reader = PackAssetReader(PackRegistry::default());
        let path = Path::new(OsStr::from_bytes(b"meshes/\xff\xfe.obj"));
        assert!(not_found(&block_on(reader.read(path))));
        assert!(not_found(&block_on(reader.read_directory(path))));
        assert!(not_found(&block_on(reader.is_directory(path))));
    }
}
