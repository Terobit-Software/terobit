use runtime_consts::pack::{
    DEV_MANIFEST_FILE, MAX_CHUNK_SIZE, MAX_MANIFEST_LEN, MAX_SIGNATURE_LEN, MIN_CHUNK_SIZE,
    MODULE_EXTENSION, TOC_LEN,
};
use snafu::{ResultExt, Snafu, ensure};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tracing::{debug, info};

use crate::HeaderReadError;
use crate::TbpkArchive;
use crate::pack::{PathError, Purpose, Target};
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
        "`{}` isn't a regular file or a directory. pass a .tbpk file or a dev directory (a pipe, socket or device would block or never end)",
        path.display()
    ))]
    NotAFile { path: PathBuf },

    // the variants below are what `TbpkArchive` rejects: tbpk v1 "readers
    // must reject", the table of contents limits and layout, tbman v1
    // "rules", and the checks on every chunk read
    #[snafu(display("pack file `{}` has an invalid common header", path.display()))]
    Header {
        path: PathBuf,
        source: HeaderReadError,
    },

    #[snafu(display(
        "pack file is {file_len} bytes, too short for the {TOC_LEN} byte table of contents, which ends at {toc_end}"
    ))]
    TocTruncated { file_len: u64, toc_end: u64 },

    #[snafu(display("failed to read the {section} section, {len} bytes at offset {offset}"))]
    ReadSection {
        section: &'static str,
        offset: u64,
        len: u64,
        source: std::io::Error,
    },

    #[snafu(display("{what} needs {len} bytes, more than this platform can address"))]
    TooLargeForMemory { what: &'static str, len: u64 },

    #[snafu(display("failed to allocate {len} bytes for {what}"))]
    Allocate {
        what: &'static str,
        len: u64,
        source: std::collections::TryReserveError,
    },

    #[snafu(display(
        "pack has no signature section (signature_len is 0), but unsigned packs are off (`allow_unsigned` is false, only dev builds and tests turn it on)"
    ))]
    UnsignedNotAllowed,

    #[snafu(display(
        "pack is signed under root key {root_key_id}, but this build trusts no root keys: `ROOT_PUBLIC_KEYS` is empty until the real root key is added, so no signed pack can be loaded outside a dev build's `--dev` mode"
    ))]
    NoTrustedRoots { root_key_id: String },

    #[snafu(display(
        "pack's certificate names root key {root_key_id}, which isn't one of the {trusted} root keys this build trusts"
    ))]
    UnknownRoot { root_key_id: String, trusted: usize },

    #[snafu(display(
        "pack's certificate was issued by root key {root_key_id}, which has been revoked"
    ))]
    RevokedRoot { root_key_id: String },

    #[snafu(display(
        "trusted root key {root_key_id} isn't a valid, non weak ed25519 key, this build's root keys are broken"
    ))]
    InvalidRootKey { root_key_id: String },

    #[snafu(display(
        "pack's certificate doesn't verify against root key {root_key_id}: the certificate was changed or signed by a different key"
    ))]
    CertificateSignatureInvalid { root_key_id: String },

    #[snafu(display(
        "pack's certificate is for {found:?} signing, only a {expected:?} certificate may sign a pack"
    ))]
    WrongCertificatePurpose { expected: Purpose, found: Purpose },

    #[snafu(display("pack was signed by key {key_id}, which has been revoked"))]
    RevokedSigningKey { key_id: String },

    #[snafu(display("pack's certified signing key {key_id} isn't a valid ed25519 key"))]
    InvalidSigningKey { key_id: String },

    #[snafu(display(
        "pack's certified signing key {key_id} is a weak (small order) ed25519 key, which can't be trusted"
    ))]
    WeakSigningKey { key_id: String },

    #[snafu(display(
        "pack's signature by key {key_id} doesn't match its manifest: the manifest or signature was changed"
    ))]
    PackSignatureInvalid { key_id: String },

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

    #[snafu(display(
        "the {section} section decodes, but isn't the canonical encoding of what it decodes to (an overlong varint), a body must be encoded exactly as postcard encodes it"
    ))]
    NonCanonical { section: &'static str },

    #[snafu(display("manifest target is {found:?}, but this is the {expected:?} side"))]
    WrongTarget { expected: Target, found: Target },

    #[snafu(display("manifest physics settings are out of range"))]
    InvalidPhysics {
        source: crate::pack::PhysicsSettingsError,
    },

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

    #[snafu(display(
        "file `{path}` is empty, so its location must be first_chunk 0, offset_in_chunk 0, but it is {first_chunk}, {offset_in_chunk}"
    ))]
    EmptyFileLocation {
        path: String,
        first_chunk: u32,
        offset_in_chunk: u32,
    },

    #[snafu(display(
        "file `{path}` starts at offset_in_chunk {offset_in_chunk}, but its first_chunk {first_chunk} only has raw_len {raw_len} bytes"
    ))]
    FileStartOutsideChunk {
        path: String,
        first_chunk: u32,
        offset_in_chunk: u32,
        raw_len: u32,
    },

    #[snafu(display("failed to read chunks[{chunk}], {len} stored bytes at file offset {offset}"))]
    ReadChunk {
        chunk: usize,
        offset: u64,
        len: u32,
        source: std::io::Error,
    },

    #[snafu(display(
        "chunks[{chunk}] stored bytes hash to {actual}, but the index says {expected}, the pack is corrupt or was tampered with"
    ))]
    ChunkHashMismatch {
        chunk: usize,
        expected: String,
        actual: String,
    },

    #[snafu(display("failed to zstd decompress chunks[{chunk}] into its raw_len {raw_len} bytes"))]
    Decompress {
        chunk: usize,
        raw_len: u32,
        source: std::io::Error,
    },

    #[snafu(display(
        "chunks[{chunk}] decompressed to {}, but its raw_len is {raw_len}, a chunk must decompress to exactly raw_len bytes",
        decompressed_len(*raw_len, *actual)
    ))]
    DecompressedLen {
        chunk: usize,
        raw_len: u32,
        actual: usize,
    },

    #[snafu(display("pack has no file at path `{path}`"))]
    FileNotFound { path: String },

    #[snafu(display("file index {file} is out of range, the pack has {files} files"))]
    NoSuchFile { file: usize, files: usize },

    #[snafu(display(
        "range at offset {offset} with len {len} doesn't fit in file `{path}`, which is {size} bytes"
    ))]
    RangeOutOfFile {
        path: String,
        offset: u64,
        len: u64,
        size: u64,
    },
}

/// `DecompressedLen` decompresses into a buffer one byte longer than
/// `raw_len`, so filling it means "more than raw_len", not an exact count
fn decompressed_len(raw_len: u32, actual: usize) -> String {
    if actual as u64 > u64::from(raw_len) {
        format!("more than {raw_len} bytes")
    } else {
        format!("{actual} bytes")
    }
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
        debug!("Reading pack at path {}", path.display());

        if path.is_dir() {
            ensure!(
                *config.get_allow_dir_read(),
                DirReadNotAllowedSnafu { path }
            );

            debug!("Path is directory, continuing as a developer package. Assuming newest version");

            let manifest = ManifestSource::from_path(&path.join(DEV_MANIFEST_FILE))
                .context(DevManifestSnafu { path })?;
            registry.set(TbpkSource::dev(&manifest, target));

            return Ok(());
        }

        debug!("Path is a file, reading it as a .tbpk archive");

        let archive = TbpkArchive::open(path, target, config)?;
        info!(
            "Opened {target:?} pack: {} files, {} chunks, {}",
            archive.manifest().files.len(),
            archive.index().chunks.len(),
            if archive.signature().is_some() {
                "signature verified"
            } else {
                "unsigned"
            }
        );

        registry.set(TbpkSource::archive(Arc::new(archive)));
        Ok(())
    }
}
