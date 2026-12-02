use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use runtime_consts::pack::{
    DEV_MANIFEST_FILE, MAX_CHUNK_SIZE, MAX_MANIFEST_LEN, MAX_SIGNATURE_LEN, MIN_CHUNK_SIZE,
    MODULE_EXTENSION, TOC_LEN,
};
use snafu::{ensure, ResultExt, Snafu};
use tracing::{debug, info};

use crate::{
    pack::{PathError, Purpose, Target},
    registry::{PackRegistry, TbpkSource},
    HeaderReadError, ManifestLoadError, ManifestSource, RuntimePackConfig, TbpkArchive,
};

/// a pack, or a dev directory standing in for one, that couldn't be read
#[derive(Debug, Snafu)]
#[snafu(visibility(pub(crate)))]
pub enum PackReadError {
    /// `path` is a directory, but reading dev directories as packs is off
    /// (`allow_dir_read` is false, the client turns it on in developer mode)
    #[snafu(display(
        "`{}` is a directory, but reading dev directories as packs is off (`allow_dir_read` is false, the client turns it on in developer mode)",
        path.display()
    ))]
    DirReadNotAllowed {
        /// the path involved
        path: PathBuf,
    },

    /// failed to load the manifest of dev directory `path`
    #[snafu(display("failed to load the manifest of dev directory `{}`", path.display()))]
    DevManifest {
        /// the path involved
        path: PathBuf,
        /// the error underneath
        #[snafu(source(from(ManifestLoadError, Box::new)))]
        source: Box<ManifestLoadError>,
    },

    /// failed to open pack file `path`
    #[snafu(display("failed to open pack file `{}`", path.display()))]
    Open {
        /// the path involved
        path: PathBuf,
        /// the error underneath
        source: std::io::Error,
    },

    /// failed to read the metadata of pack file `path`
    #[snafu(display("failed to read the metadata of pack file `{}`", path.display()))]
    Metadata {
        /// the path involved
        path: PathBuf,
        /// the error underneath
        source: std::io::Error,
    },

    /// `path` isn't a regular file or a directory. pass a .tbpk file or a dev
    /// directory (a pipe, socket or device would block or never end)
    #[snafu(display(
        "`{}` isn't a regular file or a directory. pass a .tbpk file or a dev directory (a pipe, socket or device would block or never end)",
        path.display()
    ))]
    NotAFile {
        /// the path involved
        path: PathBuf,
    },

    // the variants below are what `TbpkArchive` rejects: tbpk v1 "readers
    // must reject", the table of contents limits and layout, tbman v1
    // "rules", and the checks on every chunk read
    /// pack file `path` has an invalid common header
    #[snafu(display("pack file `{}` has an invalid common header", path.display()))]
    Header {
        /// the path involved
        path: PathBuf,
        /// the error underneath
        source: HeaderReadError,
    },

    /// pack file is `file_len` bytes, too short for the `TOC_LEN` byte table of
    /// contents, which ends at `toc_end`
    #[snafu(display(
        "pack file is {file_len} bytes, too short for the {TOC_LEN} byte table of contents, which ends at {toc_end}"
    ))]
    TocTruncated {
        /// the file's length in bytes
        file_len: u64,
        /// where the table of contents ends
        toc_end: u64,
    },

    /// failed to read the `section` section, `len` bytes at offset `offset`
    #[snafu(display("failed to read the {section} section, {len} bytes at offset {offset}"))]
    ReadSection {
        /// the section involved
        section: &'static str,
        /// offset in bytes
        offset: u64,
        /// length in bytes
        len: u64,
        /// the error underneath
        source: std::io::Error,
    },

    /// `what` needs `len` bytes, more than this platform can address
    #[snafu(display("{what} needs {len} bytes, more than this platform can address"))]
    TooLargeForMemory {
        /// what was being read or allocated
        what: &'static str,
        /// length in bytes
        len: u64,
    },

    /// failed to allocate `len` bytes for `what`
    #[snafu(display("failed to allocate {len} bytes for {what}"))]
    Allocate {
        /// what was being read or allocated
        what: &'static str,
        /// length in bytes
        len: u64,
        /// the error underneath
        source: std::collections::TryReserveError,
    },

    /// pack has no signature section (`signature_len` is 0), but unsigned packs
    /// are off (`allow_unsigned` is false, only dev builds and tests turn it
    /// on)
    #[snafu(display(
        "pack has no signature section (signature_len is 0), but unsigned packs are off (`allow_unsigned` is false, only dev builds and tests turn it on)"
    ))]
    UnsignedNotAllowed,

    /// pack is signed under root key `root_key_id`, but this build trusts no
    /// root keys: `ROOT_PUBLIC_KEYS` is empty until the real root key is added,
    /// so no signed pack can be loaded outside a dev build's `--dev` mode
    #[snafu(display(
        "pack is signed under root key {root_key_id}, but this build trusts no root keys: `ROOT_PUBLIC_KEYS` is empty until the real root key is added, so no signed pack can be loaded outside a dev build's `--dev` mode"
    ))]
    NoTrustedRoots {
        /// id of the root key named
        root_key_id: String,
    },

    /// pack's certificate names root key `root_key_id`, which isn't one of the
    /// `trusted` root keys this build trusts
    #[snafu(display(
        "pack's certificate names root key {root_key_id}, which isn't one of the {trusted} root keys this build trusts"
    ))]
    UnknownRoot {
        /// id of the root key named
        root_key_id: String,
        /// how many roots are trusted
        trusted: usize,
    },

    /// pack's certificate was issued by root key `root_key_id`, which has been
    /// revoked
    #[snafu(display(
        "pack's certificate was issued by root key {root_key_id}, which has been revoked"
    ))]
    RevokedRoot {
        /// id of the root key named
        root_key_id: String,
    },

    /// trusted root key `root_key_id` isn't a valid, non weak ed25519 key, this
    /// build's root keys are broken
    #[snafu(display(
        "trusted root key {root_key_id} isn't a valid, non weak ed25519 key, this build's root keys are broken"
    ))]
    InvalidRootKey {
        /// id of the root key named
        root_key_id: String,
    },

    /// pack's certificate doesn't verify against root key `root_key_id`: the
    /// certificate was changed or signed by a different key
    #[snafu(display(
        "pack's certificate doesn't verify against root key {root_key_id}: the certificate was changed or signed by a different key"
    ))]
    CertificateSignatureInvalid {
        /// id of the root key named
        root_key_id: String,
    },

    /// pack's certificate is for `found` signing, only a `expected` certificate
    /// may sign a pack
    #[snafu(display(
        "pack's certificate is for {found:?} signing, only a {expected:?} certificate may sign a pack"
    ))]
    WrongCertificatePurpose {
        /// what was expected
        expected: Purpose,
        /// what was found
        found: Purpose,
    },

    /// pack was signed by key `key_id`, which has been revoked
    #[snafu(display("pack was signed by key {key_id}, which has been revoked"))]
    RevokedSigningKey {
        /// the key's id
        key_id: String,
    },

    /// pack's certified signing key `key_id` isn't a valid ed25519 key
    #[snafu(display("pack's certified signing key {key_id} isn't a valid ed25519 key"))]
    InvalidSigningKey {
        /// the key's id
        key_id: String,
    },

    /// pack's certified signing key `key_id` is a weak (small order) ed25519
    /// key, which can't be trusted
    #[snafu(display(
        "pack's certified signing key {key_id} is a weak (small order) ed25519 key, which can't be trusted"
    ))]
    WeakSigningKey {
        /// the key's id
        key_id: String,
    },

    /// pack's signature by key `key_id` doesn't match its manifest: the
    /// manifest or signature was changed
    #[snafu(display(
        "pack's signature by key {key_id} doesn't match its manifest: the manifest or signature was changed"
    ))]
    PackSignatureInvalid {
        /// the key's id
        key_id: String,
    },

    /// the `section` section has an invalid common header
    #[snafu(display("the {section} section has an invalid common header"))]
    SectionHeader {
        /// the section involved
        section: &'static str,
        /// the error underneath
        source: HeaderReadError,
    },

    /// table of contents `manifest_len` is `len`, but the most a pack allows is
    /// `MAX_MANIFEST_LEN`
    #[snafu(display(
        "table of contents manifest_len is {len}, but the most a pack allows is {MAX_MANIFEST_LEN}"
    ))]
    ManifestTooLarge {
        /// length in bytes
        len: u64,
    },

    /// table of contents `signature_len` is `len`, but the most a pack allows
    /// is `MAX_SIGNATURE_LEN`
    #[snafu(display(
        "table of contents signature_len is {len}, but the most a pack allows is {MAX_SIGNATURE_LEN}"
    ))]
    SignatureTooLarge {
        /// length in bytes
        len: u64,
    },

    /// table of contents `index_len` is `toc_len`, but the manifest's index.len
    /// is `manifest_len`
    #[snafu(display(
        "table of contents index_len is {toc_len}, but the manifest's index.len is {manifest_len}"
    ))]
    IndexLenMismatch {
        /// the table of contents' length in bytes
        toc_len: u64,
        /// length of the manifest section
        manifest_len: u64,
    },

    /// table of contents `section`_offset is `offset`, but sections follow each
    /// other with no gaps, so it must be `expected`
    #[snafu(display(
        "table of contents {section}_offset is {offset}, but sections follow each other with no gaps, so it must be {expected}"
    ))]
    SectionOutOfPlace {
        /// the section involved
        section: &'static str,
        /// offset in bytes
        offset: u64,
        /// what was expected
        expected: u64,
    },

    /// table of contents `section`_offset `offset` + `section`_len `len`
    /// overflows a u64
    #[snafu(display(
        "table of contents {section}_offset {offset} + {section}_len {len} overflows a u64"
    ))]
    SectionOverflow {
        /// the section involved
        section: &'static str,
        /// offset in bytes
        offset: u64,
        /// length in bytes
        len: u64,
    },

    /// the data section ends at `data_end`, but the pack file is `file_len`
    /// bytes, the last section must end exactly at the end of the file
    #[snafu(display(
        "the data section ends at {data_end}, but the pack file is {file_len} bytes, the last section must end exactly at the end of the file"
    ))]
    SectionsDontFillFile {
        /// where the data section ends
        data_end: u64,
        /// the file's length in bytes
        file_len: u64,
    },

    /// failed to postcard decode the body of the `section` section
    #[snafu(display("failed to postcard decode the body of the {section} section"))]
    DecodeSection {
        /// the section involved
        section: &'static str,
        /// the error underneath
        source: postcard::Error,
    },

    /// the `section` section has `len` bytes left over after its body, a body
    /// must fill its section exactly
    #[snafu(display(
        "the {section} section has {len} bytes left over after its body, a body must fill its section exactly"
    ))]
    TrailingBytes {
        /// the section involved
        section: &'static str,
        /// length in bytes
        len: usize,
    },

    /// the `section` section decodes, but isn't the canonical encoding of what
    /// it decodes to (an overlong varint), a body must be encoded exactly as
    /// postcard encodes it
    #[snafu(display(
        "the {section} section decodes, but isn't the canonical encoding of what it decodes to (an overlong varint), a body must be encoded exactly as postcard encodes it"
    ))]
    NonCanonical {
        /// the section involved
        section: &'static str,
    },

    /// manifest target is `found`, but this is the `expected` side
    #[snafu(display("manifest target is {found:?}, but this is the {expected:?} side"))]
    WrongTarget {
        /// what was expected
        expected: Target,
        /// what was found
        found: Target,
    },

    /// manifest physics settings are out of range
    #[snafu(display("manifest physics settings are out of range"))]
    InvalidPhysics {
        /// the error underneath
        source: crate::pack::PhysicsSettingsError,
    },

    /// manifest `realm_id` is `found`, but realm `expected` was asked for
    #[snafu(display("manifest realm_id is {found}, but realm {expected} was asked for"))]
    WrongRealm {
        /// what was expected
        expected: u64,
        /// what was found
        found: u64,
    },

    /// manifest files[`file`] has path `path`, which breaks the pack path rules
    #[snafu(display(
        "manifest files[{file}] has path `{path}`, which breaks the pack path rules"
    ))]
    InvalidFilePath {
        /// the file involved
        file: usize,
        /// the path involved
        path: String,
        /// the error underneath
        source: PathError,
    },

    /// manifest files[`file`] has path `path`, which doesn't sort strictly
    /// after files[`file - 1`] `previous`, files must be sorted by path in byte
    /// order with no duplicates
    #[snafu(display(
        "manifest files[{file}] has path `{path}`, which doesn't sort strictly after files[{}] `{previous}`, files must be sorted by path in byte order with no duplicates",
        file - 1
    ))]
    FilesNotSorted {
        /// the file involved
        file: usize,
        /// the previous value
        previous: String,
        /// the path involved
        path: String,
    },

    /// manifest `table` entry `id` has file `file`, but the manifest only has
    /// `files` files
    #[snafu(display(
        "manifest {table} entry `{id}` has file {file}, but the manifest only has {files} files"
    ))]
    FileIndexOutOfRange {
        /// the table involved
        table: &'static str,
        /// the id involved
        id: String,
        /// the file involved
        file: u32,
        /// the files involved
        files: usize,
    },

    /// manifest has two `table` entries with the id `id`
    #[snafu(display("manifest has two {table} entries with the id `{id}`"))]
    DuplicateId {
        /// the table involved
        table: &'static str,
        /// the id involved
        id: String,
    },

    /// manifest module `id` has file `path`, but modules must be
    /// `MODULE_EXTENSION` files
    #[snafu(display(
        "manifest module `{id}` has file `{path}`, but modules must be `{MODULE_EXTENSION}` files"
    ))]
    ModuleNotWasm {
        /// the id involved
        id: String,
        /// the path involved
        path: String,
    },

    /// index section hash is `actual`, but the manifest's index.hash is
    /// `expected`
    #[snafu(display(
        "index section hash is {actual}, but the manifest's index.hash is {expected}"
    ))]
    IndexHashMismatch {
        /// what was expected
        expected: String,
        /// what was found
        actual: String,
    },

    /// index `chunk_size` is `chunk_size`, but it must be a power of two from
    /// `MIN_CHUNK_SIZE` to `MAX_CHUNK_SIZE`
    #[snafu(display(
        "index chunk_size is {chunk_size}, but it must be a power of two from {MIN_CHUNK_SIZE} to {MAX_CHUNK_SIZE}"
    ))]
    InvalidChunkSize {
        /// the chunk size given
        chunk_size: u32,
    },

    /// index chunks\[`chunk`] has offset `offset`, but the previous chunk ends
    /// at `previous_end`, chunks must be in ascending offset order and not
    /// overlap
    #[snafu(display(
        "index chunks[{chunk}] has offset {offset}, but the previous chunk ends at {previous_end}, chunks must be in ascending offset order and not overlap"
    ))]
    ChunkOutOfOrder {
        /// index of the chunk involved
        chunk: usize,
        /// offset in bytes
        offset: u64,
        /// where the previous range ended
        previous_end: u64,
    },

    /// index chunks\[`chunk`] has offset `offset` and `stored_len`,
    /// which runs past the `data_len` byte data section
    #[snafu(display(
        "index chunks[{chunk}] has offset {offset} and stored_len {stored_len}, which runs past the {data_len} byte data section"
    ))]
    ChunkPastData {
        /// index of the chunk involved
        chunk: usize,
        /// offset in bytes
        offset: u64,
        /// length as stored, in bytes
        stored_len: u32,
        /// the data section's length in bytes
        data_len: u64,
    },

    /// index chunks\[`chunk`] has `raw_len`, but it must be 1 to the
    /// `chunk_size`
    #[snafu(display(
        "index chunks[{chunk}] has raw_len {raw_len}, but it must be 1 to the chunk_size {chunk_size}"
    ))]
    ChunkRawLen {
        /// index of the chunk involved
        chunk: usize,
        /// uncompressed length in bytes
        raw_len: u32,
        /// the chunk size given
        chunk_size: u32,
    },

    /// index chunks\[`chunk`] has compression None, but its `stored_len`
    /// `stored_len` isn't its `raw_len`
    #[snafu(display(
        "index chunks[{chunk}] has compression None, but its stored_len {stored_len} isn't its raw_len {raw_len}"
    ))]
    UncompressedLenMismatch {
        /// index of the chunk involved
        chunk: usize,
        /// length as stored, in bytes
        stored_len: u32,
        /// uncompressed length in bytes
        raw_len: u32,
    },

    /// index chunks\[`chunk`] has compression Zstd, but its `stored_len`
    /// `stored_len` isn't less than its `raw_len`
    #[snafu(display(
        "index chunks[{chunk}] has compression Zstd, but its stored_len {stored_len} isn't less than its raw_len {raw_len}"
    ))]
    CompressedNotSmaller {
        /// index of the chunk involved
        chunk: usize,
        /// length as stored, in bytes
        stored_len: u32,
        /// uncompressed length in bytes
        raw_len: u32,
    },

    /// index has `index_files` file locations, but the manifest has
    /// `manifest_files` files
    #[snafu(display(
        "index has {index_files} file locations, but the manifest has {manifest_files} files"
    ))]
    FileCountMismatch {
        /// files the index lists
        index_files: usize,
        /// files the manifest lists
        manifest_files: usize,
    },

    /// file `path` (`size` bytes) starts at `offset_in_chunk`
    /// of `first_chunk`, which runs past the last chunk
    #[snafu(display(
        "file `{path}` ({size} bytes) starts at offset_in_chunk {offset_in_chunk} of first_chunk {first_chunk}, which runs past the last chunk"
    ))]
    FilePastChunks {
        /// the path involved
        path: String,
        /// size in bytes
        size: u64,
        /// index of the file's first chunk
        first_chunk: u32,
        /// offset of the file within its first chunk
        offset_in_chunk: u32,
    },

    /// file `path` is empty, so its location must be `first_chunk` 0,
    /// `offset_in_chunk` 0, but it is `first_chunk`, `offset_in_chunk`
    #[snafu(display(
        "file `{path}` is empty, so its location must be first_chunk 0, offset_in_chunk 0, but it is {first_chunk}, {offset_in_chunk}"
    ))]
    EmptyFileLocation {
        /// the path involved
        path: String,
        /// index of the file's first chunk
        first_chunk: u32,
        /// offset of the file within its first chunk
        offset_in_chunk: u32,
    },

    /// file `path` starts at `offset_in_chunk`, but its
    /// `first_chunk` only has `raw_len` bytes
    #[snafu(display(
        "file `{path}` starts at offset_in_chunk {offset_in_chunk}, but its first_chunk {first_chunk} only has raw_len {raw_len} bytes"
    ))]
    FileStartOutsideChunk {
        /// the path involved
        path: String,
        /// index of the file's first chunk
        first_chunk: u32,
        /// offset of the file within its first chunk
        offset_in_chunk: u32,
        /// uncompressed length in bytes
        raw_len: u32,
    },

    /// failed to read chunks\[`chunk`], `len` stored bytes at file offset
    /// `offset`
    #[snafu(display(
        "failed to read chunks[{chunk}], {len} stored bytes at file offset {offset}"
    ))]
    ReadChunk {
        /// index of the chunk involved
        chunk: usize,
        /// offset in bytes
        offset: u64,
        /// length in bytes
        len: u32,
        /// the error underneath
        source: std::io::Error,
    },

    /// chunks\[`chunk`] stored bytes hash to `actual`, but the index says
    /// `expected`, the pack is corrupt or was tampered with
    #[snafu(display(
        "chunks[{chunk}] stored bytes hash to {actual}, but the index says {expected}, the pack is corrupt or was tampered with"
    ))]
    ChunkHashMismatch {
        /// index of the chunk involved
        chunk: usize,
        /// what was expected
        expected: String,
        /// what was found
        actual: String,
    },

    /// failed to zstd decompress chunks\[`chunk`] into its `raw_len`
    /// bytes
    #[snafu(display(
        "failed to zstd decompress chunks[{chunk}] into its raw_len {raw_len} bytes"
    ))]
    Decompress {
        /// index of the chunk involved
        chunk: usize,
        /// uncompressed length in bytes
        raw_len: u32,
        /// the error underneath
        source: std::io::Error,
    },

    /// chunk `chunk` decompressed to a different length than its `raw_len`; a
    /// chunk must decompress to exactly `raw_len` bytes
    #[snafu(display(
        "chunks[{chunk}] decompressed to {}, but its raw_len is {raw_len}, a chunk must decompress to exactly raw_len bytes",
        decompressed_len(*raw_len, *actual)
    ))]
    DecompressedLen {
        /// index of the chunk involved
        chunk: usize,
        /// uncompressed length in bytes
        raw_len: u32,
        /// what was found
        actual: usize,
    },

    /// pack has no file at path `path`
    #[snafu(display("pack has no file at path `{path}`"))]
    FileNotFound {
        /// the path involved
        path: String,
    },

    /// file index `file` is out of range, the pack has `files` files
    #[snafu(display("file index {file} is out of range, the pack has {files} files"))]
    NoSuchFile {
        /// the file involved
        file: usize,
        /// the files involved
        files: usize,
    },

    /// range at offset `offset` with len `len` doesn't fit in file `path`,
    /// which is `size` bytes
    #[snafu(display(
        "range at offset {offset} with len {len} doesn't fit in file `{path}`, which is {size} bytes"
    ))]
    RangeOutOfFile {
        /// the path involved
        path: String,
        /// offset in bytes
        offset: u64,
        /// length in bytes
        len: u64,
        /// size in bytes
        size: u64,
    },
}

/// `DecompressedLen` decompresses into a buffer one byte longer than
/// `raw_len`, so filling it means "more than `raw_len`", not an exact count
fn decompressed_len(raw_len: u32, actual: usize) -> String {
    if actual as u64 > u64::from(raw_len) {
        format!("more than {raw_len} bytes")
    } else {
        format!("{actual} bytes")
    }
}

/// reads packs and dev directories into a [`PackRegistry`]
pub struct PackReader {}

impl PackReader {
    /// reads the pack or dev directory at `path` as `target`, checks it under
    /// `config`, and adds it to `registry`
    ///
    /// # Errors
    ///
    /// Returns a [`PackReadError`] saying why the pack was refused.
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
