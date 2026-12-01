use runtime_consts::pack::{
    DEV_MANIFEST_FILE, HEADER_LEN, MAX_CHUNK_SIZE, MAX_MANIFEST_LEN, MAX_SIGNATURE_LEN,
    MIN_CHUNK_SIZE, MODULE_EXTENSION,
};
use snafu::{ResultExt, Snafu, ensure};
use std::fs::File;
use std::path::{Path, PathBuf};
use tracing::info;

use crate::HeaderReadError;
use crate::pack::{PathError, Target};
use crate::registry::{PackRegistry, TbpkSource};
use crate::{ManifestLoadError, ManifestSource, RuntimePackConfig};

/// a pack, or a dev directory standing in for one, that couldn't be read
#[derive(Debug, Snafu)]
#[snafu(visibility(pub(crate)))]
pub enum PackReadError {
    #[snafu(display(
        "`{}` is a directory, but reading dev directories as packs is off (`allow_dir_read` is false, the client turns it on in developer mode)",
        path.display()
    ))]
    DirReadNotAllowed { path: PathBuf },

    #[snafu(display("failed to load the manifest of dev directory `{}`", path.display()))]
    DevManifest {
        path: PathBuf,
        #[snafu(source(from(ManifestLoadError, Box::new)))]
        source: Box<ManifestLoadError>,
    },

    #[snafu(display("failed to open pack file `{}`", path.display()))]
    Open {
        path: PathBuf,
        source: std::io::Error,
    },

    #[snafu(display("failed to read the metadata of pack file `{}`", path.display()))]
    Metadata {
        path: PathBuf,
        source: std::io::Error,
    },

    #[snafu(display(
        "pack file `{}` is {len} bytes, too short to hold the {HEADER_LEN} byte common header, it is truncated or not a pack",
        path.display()
    ))]
    TooShort { path: PathBuf, len: u64 },

    // the variants below are the rejections from tbpk v1 "readers must
    // reject", the table of contents limits and tbman v1 "rules". the step 1
    // read pipeline (TODO.md F1) returns them; until then they are unused.
    // no `allow(dead_code)` is needed: the enum is public, so rustc doesn't
    // warn about variants nothing constructs
    #[snafu(display("pack file `{}` has an invalid common header", path.display()))]
    Header {
        path: PathBuf,
        source: HeaderReadError,
    },

    #[snafu(display("the {section} section has an invalid common header"))]
    SectionHeader {
        section: &'static str,
        source: HeaderReadError,
    },

    #[snafu(display(
        "table of contents manifest_len is {len}, but the most a pack allows is {MAX_MANIFEST_LEN}"
    ))]
    ManifestTooLarge { len: u64 },

    #[snafu(display(
        "table of contents signature_len is {len}, but the most a pack allows is {MAX_SIGNATURE_LEN}"
    ))]
    SignatureTooLarge { len: u64 },

    #[snafu(display(
        "table of contents index_len is {toc_len}, but the manifest's index.len is {manifest_len}"
    ))]
    IndexLenMismatch { toc_len: u64, manifest_len: u64 },

    #[snafu(display(
        "table of contents {section}_offset is {offset}, but sections follow each other with no gaps, so it must be {expected}"
    ))]
    SectionOutOfPlace {
        section: &'static str,
        offset: u64,
        expected: u64,
    },

    #[snafu(display(
        "table of contents {section}_offset {offset} + {section}_len {len} overflows a u64"
    ))]
    SectionOverflow {
        section: &'static str,
        offset: u64,
        len: u64,
    },

    #[snafu(display(
        "the data section ends at {data_end}, but the pack file is {file_len} bytes, the last section must end exactly at the end of the file"
    ))]
    SectionsDontFillFile { data_end: u64, file_len: u64 },

    #[snafu(display("failed to postcard decode the body of the {section} section"))]
    DecodeSection {
        section: &'static str,
        source: postcard::Error,
    },

    #[snafu(display(
        "the {section} section has {len} bytes left over after its body, a body must fill its section exactly"
    ))]
    TrailingBytes { section: &'static str, len: usize },

    #[snafu(display("manifest target is {found:?}, but this is the {expected:?} side"))]
    WrongTarget { expected: Target, found: Target },

    #[snafu(display("manifest realm_id is {found}, but realm {expected} was asked for"))]
    WrongRealm { expected: u64, found: u64 },

    #[snafu(display("manifest files[{file}] has path `{path}`, which breaks the pack path rules"))]
    InvalidFilePath {
        file: usize,
        path: String,
        source: PathError,
    },

    #[snafu(display(
        "manifest files[{file}] has path `{path}`, which doesn't sort strictly after files[{}] `{previous}`, files must be sorted by path in byte order with no duplicates",
        file - 1
    ))]
    FilesNotSorted {
        file: usize,
        previous: String,
        path: String,
    },

    #[snafu(display(
        "manifest {table} entry `{id}` has file {file}, but the manifest only has {files} files"
    ))]
    FileIndexOutOfRange {
        table: &'static str,
        id: String,
        file: u32,
        files: usize,
    },

    #[snafu(display("manifest has two {table} entries with the id `{id}`"))]
    DuplicateId { table: &'static str, id: String },

    #[snafu(display(
        "manifest module `{id}` has file `{path}`, but modules must be `{MODULE_EXTENSION}` files"
    ))]
    ModuleNotWasm { id: String, path: String },

    #[snafu(display(
        "index section hash is {actual}, but the manifest's index.hash is {expected}"
    ))]
    IndexHashMismatch { expected: String, actual: String },

    #[snafu(display(
        "index chunk_size is {chunk_size}, but it must be a power of two from {MIN_CHUNK_SIZE} to {MAX_CHUNK_SIZE}"
    ))]
    InvalidChunkSize { chunk_size: u32 },

    #[snafu(display(
        "index chunks[{chunk}] has offset {offset}, but the previous chunk ends at {previous_end}, chunks must be in ascending offset order and not overlap"
    ))]
    ChunkOutOfOrder {
        chunk: usize,
        offset: u64,
        previous_end: u64,
    },

    #[snafu(display(
        "index chunks[{chunk}] has offset {offset} and stored_len {stored_len}, which runs past the {data_len} byte data section"
    ))]
    ChunkPastData {
        chunk: usize,
        offset: u64,
        stored_len: u32,
        data_len: u64,
    },

    #[snafu(display(
        "index chunks[{chunk}] has raw_len {raw_len}, but it must be 1 to the chunk_size {chunk_size}"
    ))]
    ChunkRawLen {
        chunk: usize,
        raw_len: u32,
        chunk_size: u32,
    },

    #[snafu(display(
        "index chunks[{chunk}] has compression None, but its stored_len {stored_len} isn't its raw_len {raw_len}"
    ))]
    UncompressedLenMismatch {
        chunk: usize,
        stored_len: u32,
        raw_len: u32,
    },

    #[snafu(display(
        "index chunks[{chunk}] has compression Zstd, but its stored_len {stored_len} isn't less than its raw_len {raw_len}"
    ))]
    CompressedNotSmaller {
        chunk: usize,
        stored_len: u32,
        raw_len: u32,
    },

    #[snafu(display(
        "index has {index_files} file locations, but the manifest has {manifest_files} files"
    ))]
    FileCountMismatch {
        index_files: usize,
        manifest_files: usize,
    },

    #[snafu(display(
        "file `{path}` ({size} bytes) starts at offset_in_chunk {offset_in_chunk} of first_chunk {first_chunk}, which runs past the last chunk"
    ))]
    FilePastChunks {
        path: String,
        size: u64,
        first_chunk: u32,
        offset_in_chunk: u32,
    },
}

pub struct PackReader {}

impl PackReader {
    #[tracing::instrument(skip_all, fields(pack = %path.display()))]
    pub fn read_pack(
        path: &Path,
        target: Target,
        config: &RuntimePackConfig,
        registry: &PackRegistry,
    ) -> Result<(), PackReadError> {
        info!("Reading pack at path {}", path.display());

        if path.is_dir() {
            ensure!(
                *config.get_allow_dir_read(),
                DirReadNotAllowedSnafu { path }
            );

            info!("Path is directory, continuing as a developer package. Assuming newest version");

            let manifest = ManifestSource::from_path(&path.join(DEV_MANIFEST_FILE))
                .context(DevManifestSnafu { path })?;
            registry.set(TbpkSource::dev(&manifest, target));

            return Ok(());
        }

        info!("path is not directory, assuming is of type file");

        let file = File::open(path).context(OpenSnafu { path })?;
        let len = file.metadata().context(MetadataSnafu { path })?.len();
        ensure!(len >= HEADER_LEN as u64, TooShortSnafu { path, len });
        info!("Pack file is {len} bytes");

        Ok(())
    }
}
