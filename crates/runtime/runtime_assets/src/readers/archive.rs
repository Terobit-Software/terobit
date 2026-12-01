//! an opened `.tbpk` archive. see "reading a pack" in docs/formats/tbpk/v1.md
//!
//! every byte of the file is hostile until a check vouches for it: lengths are
//! checked before anything is allocated, every addition is checked, the table
//! of contents is only trusted after its layout is checked against the real
//! file length, the signature is verified over the manifest bytes exactly as
//! read before the manifest is decoded, and every chunk is hashed in memory,
//! exactly as it will be used, before it is decompressed. nothing is memory
//! mapped and nothing is read from disk twice

use std::{
    collections::HashSet,
    fmt::Write as _,
    fs::File,
    ops::RangeInclusive,
    path::Path,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, MutexGuard, PoisonError,
    },
};

use runtime_consts::{
    integrity::{CHUNK, INDEX},
    pack::{
        is_valid_chunk_size, CHUNK_CACHE_BYTES, HEADER_LEN, MAX_CHUNK_SIZE, MAX_MANIFEST_LEN,
        MAX_SIGNATURE_LEN, MODULE_EXTENSION, TBMAN_CURRENT_VERSION, TBPK_CURRENT_VERSION, TOC_LEN,
    },
};
use serde::{de::DeserializeOwned, Serialize};
use snafu::{ensure, OptionExt, ResultExt};
use tracing::{debug, warn};

use super::{chunk_cache::ChunkCache, pread::PackSource};
use crate::{
    pack::{
        validate_path, CommonHeader, Compression, IndexV1, MagicValue, ManifestV1, SignatureV1,
        TableOfContents, Target,
    },
    readers::{
        signature::verify_pack_signature,
        tbpk::{
            AllocateSnafu, ChunkHashMismatchSnafu, ChunkOutOfOrderSnafu, ChunkPastDataSnafu,
            ChunkRawLenSnafu, CompressedNotSmallerSnafu, DecodeSectionSnafu, DecompressSnafu,
            DecompressedLenSnafu, DuplicateIdSnafu, EmptyFileLocationSnafu, FileCountMismatchSnafu,
            FileIndexOutOfRangeSnafu, FileNotFoundSnafu, FilePastChunksSnafu,
            FileStartOutsideChunkSnafu, FilesNotSortedSnafu, HeaderSnafu, IndexHashMismatchSnafu,
            IndexLenMismatchSnafu, InvalidChunkSizeSnafu, InvalidFilePathSnafu,
            InvalidPhysicsSnafu, ManifestTooLargeSnafu, MetadataSnafu, ModuleNotWasmSnafu,
            NoSuchFileSnafu, NonCanonicalSnafu, NotAFileSnafu, OpenSnafu, PackReadError,
            RangeOutOfFileSnafu, ReadChunkSnafu, ReadSectionSnafu, SectionHeaderSnafu,
            SectionOutOfPlaceSnafu, SectionOverflowSnafu, SectionsDontFillFileSnafu,
            SignatureTooLargeSnafu, TocTruncatedSnafu, TooLargeForMemorySnafu, TrailingBytesSnafu,
            UncompressedLenMismatchSnafu, UnsignedNotAllowedSnafu, WrongTargetSnafu,
        },
    },
    HeaderReadError, RuntimePackConfig,
};

/// `.tbpk` versions this build reads
const TBPK_VERSIONS: RangeInclusive<u16> = 1..=TBPK_CURRENT_VERSION;
/// `.tbman` versions this build reads
const TBMAN_VERSIONS: RangeInclusive<u16> = 1..=TBMAN_CURRENT_VERSION;

/// a `.tbpk` file whose header, table of contents, signature, manifest and
/// index have been checked.
///
/// file data is read chunk by chunk with `read_file` and `read_range`, which
/// take `&self` so reads can run in parallel
pub struct TbpkArchive {
    /// only ever read with positional reads, never seeked
    file: PackSource,
    header: CommonHeader,
    toc: TableOfContents,
    manifest: ManifestV1,
    index: IndexV1,
    /// the verified signature, `None` if the pack is unsigned (only accepted
    /// with `allow_unsigned`)
    signature: Option<SignatureV1>,
    /// `raw_starts[i]` is where chunk `i` starts in the raw bytes of all
    /// chunks laid end to end. one longer than `index.chunks`, the last entry
    /// is the total
    raw_starts: Vec<u64>,
    /// verified, decompressed chunks that reads only used part of, so the
    /// other files sharing them don't read and decompress them again
    cache: Mutex<ChunkCache>,
    /// chunks read from disk (and so hashed and decompressed) so far
    chunk_reads: AtomicU64,
}

impl std::fmt::Debug for TbpkArchive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TbpkArchive")
            .field("target", &self.manifest.target)
            .field("files", &self.manifest.files.len())
            .field("chunks", &self.index.chunks.len())
            .field("signed", &self.signature.is_some())
            .finish_non_exhaustive()
    }
}

impl TbpkArchive {
    /// opens the pack at `path` for the `target` side and checks everything
    /// "reading a pack" lists, except the license
    ///
    /// # Errors
    ///
    /// Returns a [`PackReadError`] saying what failed.
    #[tracing::instrument(skip_all, fields(pack = %path.display(), ?target))]
    pub fn open(
        path: &Path,
        target: Target,
        config: &RuntimePackConfig,
    ) -> Result<Self, PackReadError> {
        Self::open_with_cache(path, target, config, CHUNK_CACHE_BYTES)
    }

    /// `open` with a chunk cache of `cache_bytes` instead of
    /// `CHUNK_CACHE_BYTES`
    pub(crate) fn open_with_cache(
        path: &Path,
        target: Target,
        config: &RuntimePackConfig,
        cache_bytes: u64,
    ) -> Result<Self, PackReadError> {
        // checked before opening: opening a fifo blocks until something
        // writes to it, which would hang the client on a bad --pack-file
        let kind = std::fs::metadata(path).context(OpenSnafu { path })?;
        ensure!(kind.is_file(), NotAFileSnafu { path });
        let file = File::open(path).context(OpenSnafu { path })?;
        let metadata = file.metadata().context(MetadataSnafu { path })?;
        ensure!(metadata.is_file(), NotAFileSnafu { path });
        let file_len = metadata.len();
        debug!("Opening pack file, {file_len} bytes");
        Self::open_source(
            PackSource::File(file),
            file_len,
            path,
            target,
            config,
            cache_bytes,
        )
    }

    /// opens a pack held in memory, for tests and fuzzing. every check is the
    /// same as `open`'s, `path` only names the pack in errors
    ///
    /// # Errors
    ///
    /// Returns a [`PackReadError`] saying what failed.
    #[cfg(any(test, feature = "fuzzing"))]
    pub fn open_bytes(
        bytes: Vec<u8>,
        path: &Path,
        target: Target,
        config: &RuntimePackConfig,
    ) -> Result<Self, PackReadError> {
        let file_len = bytes.len() as u64;
        Self::open_source(
            PackSource::Memory(bytes),
            file_len,
            path,
            target,
            config,
            CHUNK_CACHE_BYTES,
        )
    }

    fn open_source(
        file: PackSource,
        file_len: u64,
        path: &Path,
        target: Target,
        config: &RuntimePackConfig,
        cache_bytes: u64,
    ) -> Result<Self, PackReadError> {
        // header. a file shorter than the header reads as zeros past its end,
        // and `read_checked` rejects it on its length before looking at them
        let mut header_bytes = [0u8; HEADER_LEN as usize];
        let have = crate::convert::usize_of(file_len.min(u64::from(HEADER_LEN)));
        if let Some(head) = header_bytes.get_mut(..have) {
            file.read_exact_at(head, 0).context(ReadSectionSnafu {
                section: "header",
                offset: 0u64,
                len: have as u64,
            })?;
        }
        let header =
            CommonHeader::read_checked(&header_bytes, MagicValue::TBPK, TBPK_VERSIONS, file_len)
                .context(HeaderSnafu { path })?;

        let toc = read_toc(&file, &header, file_len)?;
        // the manifest is read once, the signature is checked over exactly
        // those bytes, and only then are they decoded
        let manifest_raw = read_section(&file, "manifest", toc.manifest_offset, toc.manifest_len)?;
        let signature = read_signature(&file, &toc, &manifest_raw, config)?;
        let manifest = decode_manifest(&manifest_raw, target)?;
        let (index, raw_starts) = read_index(&file, &toc, &manifest)?;

        Ok(Self {
            file,
            header,
            toc,
            manifest,
            index,
            signature,
            raw_starts,
            cache: Mutex::new(ChunkCache::new(cache_bytes)),
            chunk_reads: AtomicU64::new(0),
        })
    }

    /// how many chunks have been read from disk, hashed and decompressed.
    /// cache hits don't count
    pub fn chunk_reads(&self) -> u64 {
        self.chunk_reads.load(Ordering::Relaxed)
    }

    /// bytes in the chunk cache now
    pub fn cached_bytes(&self) -> u64 {
        self.cache().bytes()
    }

    fn cache(&self) -> MutexGuard<'_, ChunkCache> {
        // the cache only holds verified copies, so whatever state a panic left
        // it in can't serve wrong bytes
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// the pack's common header
    pub const fn header(&self) -> &CommonHeader {
        &self.header
    }

    /// the pack's table of contents
    pub const fn toc(&self) -> &TableOfContents {
        &self.toc
    }

    /// the pack's verified manifest
    pub const fn manifest(&self) -> &ManifestV1 {
        &self.manifest
    }

    /// the pack's verified index
    pub const fn index(&self) -> &IndexV1 {
        &self.index
    }

    /// the verified signature, `None` if the pack is unsigned
    pub const fn signature(&self) -> Option<&SignatureV1> {
        self.signature.as_ref()
    }

    /// the whole file at `path`, a path from the manifest's `files`
    ///
    /// # Errors
    ///
    /// Returns a [`PackReadError`] saying what failed.
    pub fn read_file(&self, path: &str) -> Result<Vec<u8>, PackReadError> {
        let file = self
            .manifest
            .files
            .binary_search_by(|f| f.path.as_str().cmp(path))
            .ok()
            .context(FileNotFoundSnafu { path })?;
        let size = self.manifest.files.get(file).map_or(0, |f| f.size);
        self.read_range(file, 0, size)
    }

    /// `len` bytes from `offset` in file number `file` (its position in the
    /// manifest's `files`). reads, hashes and decompresses every chunk the
    /// range touches
    ///
    /// # Errors
    ///
    /// Returns a [`PackReadError`] saying what failed.
    pub fn read_range(&self, file: usize, offset: u64, len: u64) -> Result<Vec<u8>, PackReadError> {
        let files = self.manifest.files.len();
        let entry = self
            .manifest
            .files
            .get(file)
            .context(NoSuchFileSnafu { file, files })?;
        let location = self
            .index
            .files
            .get(file)
            .context(NoSuchFileSnafu { file, files })?;
        let range_error = || RangeOutOfFileSnafu {
            path: entry.path.as_str(),
            offset,
            len,
            size: entry.size,
        };
        let end = offset.checked_add(len).with_context(range_error)?;
        ensure!(end <= entry.size, range_error());

        // the length comes from the manifest, which a hostile pack controls,
        // so only one chunk's worth is reserved up front. the rest is reserved
        // as verified chunks are appended, so a pack can't make a read ask for
        // more memory than the bytes it actually verified
        let mut out = with_capacity(
            len.min(u64::from(MAX_CHUNK_SIZE)),
            "the requested file range",
        )?;
        if len == 0 {
            return Ok(out);
        }

        // where the range starts in the raw bytes of all chunks end to end.
        // `open` checked the whole file fits, so this can't run past the end
        let past_chunks = || FilePastChunksSnafu {
            path: entry.path.as_str(),
            size: entry.size,
            first_chunk: location.first_chunk,
            offset_in_chunk: location.offset_in_chunk,
        };
        let mut pos = self
            .raw_starts
            .get(location.first_chunk as usize)
            .and_then(|start| start.checked_add(u64::from(location.offset_in_chunk)))
            .and_then(|start| start.checked_add(offset))
            .with_context(past_chunks)?;
        let chunks = self.index.chunks.len();
        let mut chunk = self
            .raw_starts
            .get(..chunks)
            .map_or(0, |starts| starts.partition_point(|start| *start <= pos))
            .checked_sub(1)
            .with_context(past_chunks)?;

        while (out.len() as u64) < len {
            let cached = self.cache().get(chunk);
            let raw = match cached {
                Some(raw) => raw,
                None => self.chunk_raw(chunk)?,
            };
            let chunk_start = self
                .raw_starts
                .get(chunk)
                .copied()
                .with_context(past_chunks)?;
            let within = crate::convert::usize_of(pos - chunk_start);
            let wanted = crate::convert::usize_of(len - out.len() as u64);
            let bytes = raw
                .get(within..)
                .map(|rest| rest.get(..wanted).unwrap_or(rest))
                .filter(|bytes| !bytes.is_empty())
                .with_context(past_chunks)?;
            out.try_reserve(bytes.len()).context(AllocateSnafu {
                what: "the requested file range",
                len,
            })?;
            out.extend_from_slice(bytes);
            // a read that used all of a chunk won't need it again, only a
            // chunk shared with other files is worth keeping
            if bytes.len() < raw.len() {
                self.cache().insert(chunk, Arc::clone(&raw));
            }
            pos += bytes.len() as u64;
            chunk += 1;
        }
        Ok(out)
    }

    /// chunk `chunk`'s raw bytes: read once into memory, hashed, then
    /// decompressed from that same buffer
    fn chunk_raw(&self, chunk: usize) -> Result<Arc<Vec<u8>>, PackReadError> {
        let entry = self.index.chunks.get(chunk).context(FilePastChunksSnafu {
            path: String::new(),
            size: 0u64,
            first_chunk: crate::convert::u32_of(chunk),
            offset_in_chunk: 0u32,
        })?;
        let offset =
            self.toc
                .data_offset
                .checked_add(entry.offset)
                .context(ChunkPastDataSnafu {
                    chunk,
                    offset: entry.offset,
                    stored_len: entry.stored_len,
                    data_len: self.toc.data_len,
                })?;

        self.chunk_reads.fetch_add(1, Ordering::Relaxed);
        let mut stored = zeroed(u64::from(entry.stored_len), "a chunk's stored bytes")?;
        self.file
            .read_exact_at(&mut stored, offset)
            .context(ReadChunkSnafu {
                chunk,
                offset,
                len: entry.stored_len,
            })?;

        let actual = blake3::derive_key(CHUNK, &stored);
        ensure!(
            actual == entry.hash,
            ChunkHashMismatchSnafu {
                chunk,
                expected: hex(&entry.hash),
                actual: hex(&actual),
            }
        );

        match entry.compression {
            // `open` checked stored_len == raw_len
            Compression::None => Ok(Arc::new(stored)),
            Compression::Zstd => {
                // one byte more than raw_len, so a chunk that would inflate
                // past it either fills that byte or fails, and is rejected
                // either way. raw_len is at most MAX_CHUNK_SIZE
                let mut raw = zeroed(u64::from(entry.raw_len) + 1, "a chunk's raw bytes")?;
                let written = zstd::bulk::decompress_to_buffer(&stored, &mut raw[..]).context(
                    DecompressSnafu {
                        chunk,
                        raw_len: entry.raw_len,
                    },
                )?;
                ensure!(
                    written as u64 == u64::from(entry.raw_len),
                    DecompressedLenSnafu {
                        chunk,
                        raw_len: entry.raw_len,
                        actual: written,
                    }
                );
                raw.truncate(written);
                Ok(Arc::new(raw))
            }
        }
    }
}

/// reads the table of contents and checks its limits and layout: sections
/// in order, starting right after it, with no gaps or overlaps, ending
/// exactly at the end of the file
fn read_toc(
    file: &PackSource,
    header: &CommonHeader,
    file_len: u64,
) -> Result<TableOfContents, PackReadError> {
    // the body, and so the table of contents, starts at header_len (HEADER.md
    // reading rule 6). a u32 plus 64 can't overflow a u64
    let toc_start = u64::from(header.header_length);
    let toc_end = toc_start + TOC_LEN;
    ensure!(toc_end <= file_len, TocTruncatedSnafu { file_len, toc_end });

    let mut bytes = [0u8; crate::pack::TOC_BYTES];
    file.read_exact_at(&mut bytes, toc_start)
        .context(ReadSectionSnafu {
            section: "table of contents",
            offset: toc_start,
            len: TOC_LEN,
        })?;
    let toc = TableOfContents::from_bytes(&bytes);
    check_toc(&toc, toc_end, file_len)?;
    debug!(
        "Table of contents: manifest {} bytes, signature {} bytes, index {} bytes, data {} bytes",
        toc.manifest_len, toc.signature_len, toc.index_len, toc.data_len
    );
    Ok(toc)
}

/// the table of contents' limits and layout: sections in order from
/// `toc_end`, with no gaps or overlaps, ending exactly at `file_len`
pub(super) fn check_toc(
    toc: &TableOfContents,
    toc_end: u64,
    file_len: u64,
) -> Result<(), PackReadError> {
    ensure!(
        toc.manifest_len <= MAX_MANIFEST_LEN,
        ManifestTooLargeSnafu {
            len: toc.manifest_len
        }
    );
    ensure!(
        toc.signature_len <= MAX_SIGNATURE_LEN,
        SignatureTooLargeSnafu {
            len: toc.signature_len
        }
    );

    let mut expected = toc_end;
    for (section, offset, len) in [
        ("manifest", toc.manifest_offset, toc.manifest_len),
        ("signature", toc.signature_offset, toc.signature_len),
        ("index", toc.index_offset, toc.index_len),
        ("data", toc.data_offset, toc.data_len),
    ] {
        ensure!(
            offset == expected,
            SectionOutOfPlaceSnafu {
                section,
                offset,
                expected
            }
        );
        expected = offset.checked_add(len).context(SectionOverflowSnafu {
            section,
            offset,
            len,
        })?;
    }
    ensure!(
        expected == file_len,
        SectionsDontFillFileSnafu {
            data_end: expected,
            file_len
        }
    );
    Ok(())
}

/// reads and verifies the signature section over `manifest_raw`. `None` if
/// it's empty, which is only accepted when unsigned packs are allowed. a
/// signed pack is always verified, dev build or not
fn read_signature(
    file: &PackSource,
    toc: &TableOfContents,
    manifest_raw: &[u8],
    config: &RuntimePackConfig,
) -> Result<Option<SignatureV1>, PackReadError> {
    if toc.signature_len == 0 {
        ensure!(*config.get_allow_unsigned(), UnsignedNotAllowedSnafu);
        warn!(
            "Pack is unsigned. It is only accepted because `allow_unsigned` is on, which only dev builds and tests do"
        );
        return Ok(None);
    }
    let raw = read_section(file, "signature", toc.signature_offset, toc.signature_len)?;
    verify_pack_signature(&raw, manifest_raw, config).map(Some)
}

/// checks the manifest section's common header, decodes it and enforces the
/// tbman v1 rules. only call it once the signature, if any, is verified
pub(super) fn decode_manifest(raw: &[u8], target: Target) -> Result<ManifestV1, PackReadError> {
    let header =
        section_header(raw, MagicValue::TBMN, TBMAN_VERSIONS).context(SectionHeaderSnafu {
            section: "manifest",
        })?;
    let body = raw.get(header.header_length as usize..).unwrap_or_default();
    let manifest: ManifestV1 = decode_exact("manifest", body)?;
    check_manifest(&manifest, target)?;
    debug!(
        "Manifest: {:?} side, realm {}, pack version {}, {} files, {} assets, {} modules",
        manifest.target,
        manifest.realm_id,
        manifest.pack_version,
        manifest.files.len(),
        manifest.assets.len(),
        manifest.modules.len()
    );
    Ok(manifest)
}

/// the "rules" in docs/formats/tbman/v1.md
pub(super) fn check_manifest(manifest: &ManifestV1, target: Target) -> Result<(), PackReadError> {
    ensure!(
        manifest.target == target,
        WrongTargetSnafu {
            expected: target,
            found: manifest.target
        }
    );
    // TODO: reject a realm_id other than the one asked for, once realms exist
    // (`WrongRealm`)
    manifest.physics.validate().context(InvalidPhysicsSnafu)?;

    let files = manifest.files.len();
    let mut previous: Option<&str> = None;
    for (file, entry) in manifest.files.iter().enumerate() {
        validate_path(&entry.path).context(InvalidFilePathSnafu {
            file,
            path: &entry.path,
        })?;
        if let Some(previous) = previous {
            ensure!(
                previous < entry.path.as_str(),
                FilesNotSortedSnafu {
                    file,
                    previous,
                    path: &entry.path
                }
            );
        }
        previous = Some(&entry.path);
    }

    for (table, entries) in [
        (
            "assets",
            manifest
                .assets
                .iter()
                .map(|a| (&a.id, a.file))
                .collect::<Vec<_>>(),
        ),
        (
            "modules",
            manifest
                .modules
                .iter()
                .map(|m| (&m.id, m.file))
                .collect::<Vec<_>>(),
        ),
    ] {
        let mut ids = HashSet::with_capacity(entries.len());
        for (id, file) in entries {
            let entry = manifest
                .files
                .get(file as usize)
                .context(FileIndexOutOfRangeSnafu {
                    table,
                    id,
                    file,
                    files,
                })?;
            ensure!(ids.insert(id), DuplicateIdSnafu { table, id });
            if table == "modules" {
                ensure!(
                    entry.path.ends_with(MODULE_EXTENSION),
                    ModuleNotWasmSnafu {
                        id,
                        path: &entry.path
                    }
                );
            }
        }
    }
    Ok(())
}

/// reads the index section, checks its length and hash against the manifest
/// before decoding it, then enforces the tbpk v1 index rules. returns the
/// index and where each chunk starts in the raw bytes
fn read_index(
    file: &PackSource,
    toc: &TableOfContents,
    manifest: &ManifestV1,
) -> Result<(IndexV1, Vec<u64>), PackReadError> {
    ensure!(
        toc.index_len == manifest.index.len,
        IndexLenMismatchSnafu {
            toc_len: toc.index_len,
            manifest_len: manifest.index.len
        }
    );
    let raw = read_section(file, "index", toc.index_offset, toc.index_len)?;
    let actual = blake3::derive_key(INDEX, &raw);
    ensure!(
        actual == manifest.index.hash,
        IndexHashMismatchSnafu {
            expected: hex(&manifest.index.hash),
            actual: hex(&actual),
        }
    );
    let index: IndexV1 = decode_exact("index", &raw)?;
    let raw_starts = check_index(&index, manifest, toc.data_len)?;
    debug!(
        "Index: chunk size {}, {} chunks, {} raw bytes",
        index.chunk_size,
        index.chunks.len(),
        raw_starts.last().copied().unwrap_or_default()
    );
    Ok((index, raw_starts))
}

/// the index rules in docs/formats/tbpk/v1.md
#[allow(
    clippy::too_many_lines,
    reason = "one ordered list of index checks; each relies on the ones before it"
)]
pub(super) fn check_index(
    index: &IndexV1,
    manifest: &ManifestV1,
    data_len: u64,
) -> Result<Vec<u64>, PackReadError> {
    let chunk_size = index.chunk_size;
    ensure!(
        is_valid_chunk_size(chunk_size),
        InvalidChunkSizeSnafu { chunk_size }
    );

    let mut raw_starts = Vec::with_capacity(index.chunks.len().saturating_add(1));
    let mut raw_total = 0u64;
    let mut previous_offset = 0u64;
    let mut previous_end = 0u64;
    for (chunk, entry) in index.chunks.iter().enumerate() {
        let offset = entry.offset;
        ensure!(
            chunk == 0 || (offset > previous_offset && offset >= previous_end),
            ChunkOutOfOrderSnafu {
                chunk,
                offset,
                previous_end
            }
        );
        let past_data = ChunkPastDataSnafu {
            chunk,
            offset,
            stored_len: entry.stored_len,
            data_len,
        };
        let end = offset
            .checked_add(u64::from(entry.stored_len))
            .context(past_data)?;
        ensure!(end <= data_len, past_data);

        ensure!(
            (1..=chunk_size).contains(&entry.raw_len),
            ChunkRawLenSnafu {
                chunk,
                raw_len: entry.raw_len,
                chunk_size
            }
        );
        match entry.compression {
            Compression::None => ensure!(
                entry.stored_len == entry.raw_len,
                UncompressedLenMismatchSnafu {
                    chunk,
                    stored_len: entry.stored_len,
                    raw_len: entry.raw_len
                }
            ),
            Compression::Zstd => ensure!(
                entry.stored_len < entry.raw_len,
                CompressedNotSmallerSnafu {
                    chunk,
                    stored_len: entry.stored_len,
                    raw_len: entry.raw_len
                }
            ),
        }

        raw_starts.push(raw_total);
        // each chunk's stored bytes are at least one byte, except a zstd
        // chunk's, but the chunk count is bounded by the index length, so
        // this can only overflow on a hostile index
        raw_total =
            raw_total
                .checked_add(u64::from(entry.raw_len))
                .context(ChunkPastDataSnafu {
                    chunk,
                    offset,
                    stored_len: entry.stored_len,
                    data_len,
                })?;
        previous_offset = offset;
        previous_end = end;
    }
    raw_starts.push(raw_total);

    ensure!(
        index.files.len() == manifest.files.len(),
        FileCountMismatchSnafu {
            index_files: index.files.len(),
            manifest_files: manifest.files.len()
        }
    );

    for (entry, location) in manifest.files.iter().zip(&index.files) {
        let path = entry.path.as_str();
        let first_chunk = location.first_chunk;
        let offset_in_chunk = location.offset_in_chunk;
        if entry.size == 0 {
            ensure!(
                first_chunk == 0 && offset_in_chunk == 0,
                EmptyFileLocationSnafu {
                    path,
                    first_chunk,
                    offset_in_chunk
                }
            );
            continue;
        }

        let past_chunks = FilePastChunksSnafu {
            path,
            size: entry.size,
            first_chunk,
            offset_in_chunk,
        };
        let chunk = index
            .chunks
            .get(first_chunk as usize)
            .context(past_chunks)?;
        ensure!(
            offset_in_chunk < chunk.raw_len,
            FileStartOutsideChunkSnafu {
                path,
                first_chunk,
                offset_in_chunk,
                raw_len: chunk.raw_len
            }
        );
        let end = raw_starts
            .get(first_chunk as usize)
            .and_then(|start| start.checked_add(u64::from(offset_in_chunk)))
            .and_then(|start| start.checked_add(entry.size))
            .context(past_chunks)?;
        ensure!(end <= raw_total, past_chunks);
    }

    Ok(raw_starts)
}

/// checks the common header of a file nested in a section. a section
/// shorter than a header reads as zeros past its end, and is rejected on its
/// length before they are looked at
pub(super) fn section_header(
    raw: &[u8],
    magic: MagicValue,
    versions: RangeInclusive<u16>,
) -> Result<CommonHeader, HeaderReadError> {
    let mut bytes = [0u8; HEADER_LEN as usize];
    let have = raw.len().min(bytes.len());
    if let (Some(to), Some(from)) = (bytes.get_mut(..have), raw.get(..have)) {
        to.copy_from_slice(from);
    }
    CommonHeader::read_checked(&bytes, magic, versions, raw.len() as u64)
}

/// decodes exactly one `T` that fills `bytes`
/// decodes exactly one `T` that fills `bytes`, in its one canonical
/// encoding. postcard accepts overlong varints (`0x80 0x00` for `0`), so a
/// value is encoded again and must give back `bytes`, or one value would have
/// many byte strings
pub(super) fn decode_exact<T: DeserializeOwned + Serialize>(
    section: &'static str,
    bytes: &[u8],
) -> Result<T, PackReadError> {
    let (value, rest) =
        postcard::take_from_bytes::<T>(bytes).context(DecodeSectionSnafu { section })?;
    ensure!(
        rest.is_empty(),
        TrailingBytesSnafu {
            section,
            len: rest.len()
        }
    );
    // the encoding is never longer than `bytes`, which are already in memory
    let canonical = postcard::to_allocvec(&value).context(DecodeSectionSnafu { section })?;
    ensure!(canonical == bytes, NonCanonicalSnafu { section });
    Ok(value)
}

/// reads a whole section into memory. the caller has checked it lies inside
/// the file
fn read_section(
    file: &PackSource,
    section: &'static str,
    offset: u64,
    len: u64,
) -> Result<Vec<u8>, PackReadError> {
    let mut bytes = zeroed(len, section)?;
    file.read_exact_at(&mut bytes, offset)
        .context(ReadSectionSnafu {
            section,
            offset,
            len,
        })?;
    Ok(bytes)
}

/// an empty vec with room for `len` bytes, or an error if that can't be
/// allocated, instead of aborting
fn with_capacity(len: u64, what: &'static str) -> Result<Vec<u8>, PackReadError> {
    let n = usize::try_from(len)
        .ok()
        .context(TooLargeForMemorySnafu { what, len })?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(n)
        .context(AllocateSnafu { what, len })?;
    Ok(bytes)
}

/// `len` zero bytes, or an error if they can't be allocated
fn zeroed(len: u64, what: &'static str) -> Result<Vec<u8>, PackReadError> {
    let mut bytes = with_capacity(len, what)?;
    // fits, `with_capacity` checked it converts
    bytes.resize(crate::convert::usize_of(len), 0);
    Ok(bytes)
}

/// lowercase hex, for hashes in errors
pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut hex, b| {
        let _ = write!(hex, "{b:02x}");
        hex
    })
}

#[cfg(test)]
#[cfg(feature = "writer")]
#[path = "archive_tests.rs"]
mod tests;
