//! fuzz harnesses for the pack reader, behind the `fuzzing` feature. the
//! cargo-fuzz targets in `fuzz/` call these, and the same inputs replay on
//! stable in nextest (`fuzz/regressions/pack_*`)
//!
//! - `pack_open`: arbitrary bytes as a whole `.tbpk`
//! - `pack_read`: a valid built pack, structurally mutated, then opened and
//!   every file read
//! - `pack_sections`: raw bytes straight into each decoder
//!
//! every pack is opened under all four configs (`allow_unsigned` and dev root
//! trust, each on and off). besides "never panic", the harness checks:
//! - loosening the config never turns an open into a failure, and a signed pack
//!   opens the same whether or not unsigned packs are allowed
//! - a file that reads is exactly its manifest size
//! - an independent oracle reads every chunk straight from the input, hashes
//!   and decompresses it. a read only succeeds if every chunk it touches
//!   verified, its bytes are exactly the oracle's, and a read whose chunks all
//!   verified and decompressed must succeed

#![allow(
    clippy::cast_possible_truncation,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]
#![allow(
    clippy::missing_panics_doc,
    reason = "test helper: panicking is how it reports failure"
)]
#![allow(
    clippy::too_many_lines,
    reason = "a table-driven test reads best as one function"
)]

use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
};

use arbitrary::Arbitrary;
use ed25519_dalek::{Signer, SigningKey};
use runtime_consts::{
    integrity::{CHUNK, INDEX},
    pack::{
        DEFAULT_CHUNK_SIZE, HEADER_LEN, MAX_CHUNK_SIZE, MIN_CHUNK_SIZE, TBMAN_CURRENT_VERSION,
        TBPK_CURRENT_VERSION, TBSIG_CURRENT_VERSION, TOC_LEN,
    },
};

use super::{
    archive::{
        check_index, check_manifest, check_toc, decode_exact, decode_manifest, section_header,
    },
    signature::verify_pack_signature,
};
use crate::{
    pack::{
        insecure_dev_root::DEV_ROOT_SEED,
        pack_digest,
        writers::{certify, PackSigner, PackWriter},
        CommonHeader, Compression, IndexRef, IndexV1, MagicValue, ManifestV1, Purpose, SignatureV1,
        TableOfContents, Target, TbManifest, TbSignature,
    },
    PackReadError, RuntimePackConfig, TbpkArchive,
};

/// the oracle only decompresses this many raw bytes per file, so a pack that
/// claims huge chunks doesn't make the harness itself run out of memory
const ORACLE_RAW_LIMIT: u64 = 64 * 1024 * 1024;

/// the four configs: `(allow_unsigned, trust_dev_root)`, strictest first
const CONFIGS: [(bool, bool); 4] = [(false, false), (true, false), (false, true), (true, true)];

fn config((allow_unsigned, trust_dev_root): (bool, bool)) -> RuntimePackConfig {
    let mut config = RuntimePackConfig::default();
    config.set_allow_unsigned(allow_unsigned);
    config.set_trust_dev_root(trust_dev_root);
    config
}

fn fuzz_path() -> &'static Path {
    Path::new("fuzz.tbpk")
}

/// opens `bytes` as `target`, and as the side its manifest names if that's
/// the other one, so server packs get past the target check too
fn open(
    bytes: &[u8],
    target: Target,
    config: &RuntimePackConfig,
) -> Result<TbpkArchive, PackReadError> {
    match TbpkArchive::open_bytes(bytes.to_vec(), fuzz_path(), target, config) {
        Err(PackReadError::WrongTarget { found, .. }) => {
            TbpkArchive::open_bytes(bytes.to_vec(), fuzz_path(), found, config)
        }
        other => other,
    }
}

/// opens `bytes` under every config, checks the configs agree, and returns
/// the archive the loosest config opened, if any
fn open_every_config(bytes: &[u8], target: Target) -> Option<TbpkArchive> {
    let results: Vec<Result<TbpkArchive, PackReadError>> = CONFIGS
        .iter()
        .map(|&c| open(bytes, target, &config(c)))
        .collect();
    let opened: Vec<bool> = results.iter().map(Result::is_ok).collect();
    let [strict, unsigned, dev, loose] = [opened[0], opened[1], opened[2], opened[3]];
    // loosening never refuses what a stricter config accepted
    assert!(!strict || (unsigned && dev && loose), "{opened:?}");
    assert!(!unsigned || loose, "{opened:?}");
    assert!(!dev || loose, "{opened:?}");

    let signed = results
        .iter()
        .find_map(|r| r.as_ref().ok())
        .map(|archive| archive.signature().is_some());
    match signed {
        // a signed pack never depends on allow_unsigned
        Some(true) => {
            assert_eq!(strict, unsigned, "{opened:?}");
            assert_eq!(dev, loose, "{opened:?}");
        }
        // an unsigned pack never opens without allow_unsigned
        Some(false) => assert!(!strict && !dev, "{opened:?}"),
        None => {}
    }
    let archive = results.into_iter().rev().find_map(Result::ok);
    if let Some(archive) = &archive {
        // an opened pack's physics settings are always in range
        assert_eq!(archive.manifest().physics.validate(), Ok(()));
    }
    archive
}

/// a chunk read straight from the pack bytes, the way the format says, not
/// the way the reader does. `None` if it doesn't verify or decompress
fn oracle_chunk(
    bytes: &[u8],
    toc: &TableOfContents,
    index: &IndexV1,
    chunk: usize,
) -> Option<Vec<u8>> {
    let entry = index.chunks.get(chunk)?;
    let start = toc.data_offset.checked_add(entry.offset)?;
    let end = start.checked_add(u64::from(entry.stored_len))?;
    let stored = bytes.get(usize::try_from(start).ok()?..usize::try_from(end).ok()?)?;
    if blake3::derive_key(CHUNK, stored) != entry.hash {
        return None;
    }
    let raw = match entry.compression {
        Compression::None => stored.to_vec(),
        // capped at raw_len, so a decompression bomb can't run the oracle
        // itself out of memory
        Compression::Zstd => zstd::bulk::decompress(stored, entry.raw_len as usize).ok()?,
    };
    (raw.len() as u64 == u64::from(entry.raw_len)).then_some(raw)
}

/// what reading `len` bytes from `offset` in file `file` must give: `Some`
/// bytes if every chunk it touches verifies, `None` if one doesn't, and
/// `Err(())` if the oracle won't decide (too big)
fn oracle_range(
    bytes: &[u8],
    archive: &TbpkArchive,
    file: usize,
    offset: u64,
    len: u64,
) -> Result<Option<Vec<u8>>, ()> {
    let index = archive.index();
    let toc = archive.toc();
    let location = index.files.get(file).ok_or(())?;
    if len == 0 {
        return Ok(Some(Vec::new()));
    }
    let mut chunk_start = 0u64;
    let mut start = None;
    for (i, chunk) in index.chunks.iter().enumerate() {
        if i == location.first_chunk as usize {
            start = chunk_start
                .checked_add(u64::from(location.offset_in_chunk))
                .and_then(|s| s.checked_add(offset));
            break;
        }
        chunk_start = chunk_start
            .checked_add(u64::from(chunk.raw_len))
            .ok_or(())?;
    }
    let start = start.ok_or(())?;
    let end = start.checked_add(len).ok_or(())?;

    let mut out = Vec::new();
    let mut pos = 0u64;
    let mut decompressed = 0u64;
    for (i, chunk) in index.chunks.iter().enumerate() {
        let chunk_end = pos + u64::from(chunk.raw_len);
        if chunk_end > start && pos < end {
            decompressed += u64::from(chunk.raw_len);
            if decompressed > ORACLE_RAW_LIMIT {
                return Err(());
            }
            let Some(raw) = oracle_chunk(bytes, toc, index, i) else {
                return Ok(None);
            };
            let from = start.max(pos) - pos;
            let to = end.min(chunk_end) - pos;
            out.extend_from_slice(&raw[from as usize..to as usize]);
        }
        if pos >= end {
            break;
        }
        pos = chunk_end;
    }
    Ok(Some(out))
}

/// checks one read against the oracle
fn check_read(
    bytes: &[u8],
    archive: &TbpkArchive,
    file: usize,
    offset: u64,
    len: u64,
    result: &Result<Vec<u8>, PackReadError>,
) {
    let size = archive.manifest().files.get(file).map(|f| f.size);
    let in_file = size.is_some_and(|size| offset.checked_add(len).is_some_and(|end| end <= size));
    if !in_file {
        assert!(
            result.is_err(),
            "read {file} {offset}+{len} outside the file succeeded"
        );
        return;
    }
    let Ok(expected) = oracle_range(bytes, archive, file, offset, len) else {
        return;
    };
    match (result, expected) {
        (Ok(read), Some(expected)) => {
            assert_eq!(read.len() as u64, len);
            assert!(
                *read == expected,
                "file {file} {offset}+{len} read different bytes than the oracle"
            );
        }
        (Ok(_), None) => {
            panic!("file {file} {offset}+{len} read, but a chunk it touches doesn't verify")
        }
        (Err(e), Some(_)) => panic!(
            "file {file} {offset}+{len} failed though every chunk verifies: {}",
            snafu::Report::from_error(e)
        ),
        (Err(_), None) => {}
    }
}

/// reads every file twice (the second time mostly from the chunk cache) and
/// the extra ranges, checking each against the oracle
fn read_everything(bytes: &[u8], archive: &TbpkArchive, ranges: &[(u16, u64, u64)]) {
    let files = archive.manifest().files.clone();
    let mut first = Vec::with_capacity(files.len());
    for (file, entry) in files.iter().enumerate() {
        let result = archive.read_file(&entry.path);
        if let Ok(read) = &result {
            assert_eq!(read.len() as u64, entry.size, "`{}`", entry.path);
        }
        check_read(bytes, archive, file, 0, entry.size, &result);
        first.push(result.ok());
    }
    for (file, entry) in files.iter().enumerate().rev() {
        let again = archive.read_file(&entry.path).ok();
        if let (Some(again), Some(Some(first))) = (&again, first.get(file)) {
            assert!(
                again == first,
                "`{}` read differently the second time",
                entry.path
            );
        }
    }
    for &(file, offset, len) in ranges {
        let file = usize::from(file);
        let result = archive.read_range(file, offset, len);
        check_read(bytes, archive, file, offset, len, &result);
    }
}

/// `pack_open`: `data` is a whole `.tbpk`
pub fn pack_open(data: &[u8]) {
    if let Some(archive) = open_every_config(data, Target::Client) {
        read_everything(data, &archive, &[]);
    }
}

// pack_read

/// one of the cached base packs, by index
#[derive(Debug)]
struct Base {
    name: &'static str,
    bytes: Vec<u8>,
}

fn basic1() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/examples/source_to_tbpk/basic1/manifest.toml")
}

fn golden(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/golden/v1")
        .join(name)
}

/// the key fuzzed packs are signed with, certified by the dev root
fn signer_key() -> SigningKey {
    SigningKey::from_bytes(&[0x5a; 32])
}

fn signer() -> Option<PackSigner> {
    let key = signer_key();
    let cert = certify(
        &SigningKey::from_bytes(&DEV_ROOT_SEED),
        Purpose::Pack,
        key.verifying_key().to_bytes(),
    );
    PackSigner::new(key, cert).ok()
}

fn build(manifest: &Path, target: Target, chunk_size: u32, signed: bool) -> Option<Vec<u8>> {
    let mut writer = PackWriter::new().with_chunk_size(chunk_size).ok()?;
    if signed {
        writer = writer.with_signer(signer()?);
    }
    writer.load_manifest(manifest).ok()?;
    writer.build_tbpk(target).ok()?;
    let out = std::env::temp_dir().join(format!(
        "terobit_fuzz_base_{}_{target:?}_{chunk_size}_{signed}.tbpk",
        std::process::id()
    ));
    writer.write_tbpk_out(&out).ok()?;
    let bytes = std::fs::read(&out).ok();
    let _ = std::fs::remove_file(out);
    bytes
}

/// the rich dev directory from the archive tests: noise, compressible text,
/// files spanning chunks, tiny files sharing a chunk, an empty file and a
/// module
fn rich_pack() -> Option<Vec<u8>> {
    let dir = std::env::temp_dir().join(format!("terobit_fuzz_rich_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut state = 0x5eedu64;
    let mut noise = |len: usize| -> Vec<u8> {
        (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state as u8
            })
            .collect()
    };
    let text: Vec<u8> = b"the quick brown fox jumps over the lazy dog\n"
        .iter()
        .copied()
        .cycle()
        .take(200 * 1024)
        .collect();
    let files: [(&str, Vec<u8>); 7] = [
        ("big/noise.bin", noise(300 * 1024)),
        ("text/compressible.txt", text),
        ("text/medium.bin", noise(100 * 1024)),
        ("tiny/a.txt", b"alpha".to_vec()),
        ("tiny/b.txt", noise(3000)),
        ("tiny/empty.txt", Vec::new()),
        ("modules/main.wasm", b"\0asm\x01\0\0\0".to_vec()),
    ];
    for (path, bytes) in &files {
        let full = dir.join(path);
        std::fs::create_dir_all(full.parent()?).ok()?;
        std::fs::write(full, bytes).ok()?;
    }
    std::fs::write(
        dir.join("manifest.toml"),
        "realm_id = 1\nowner_id = 1\npack_version = 1\naccess = \"free\"\n[assets]\n\
         \"self:noise\" = \"big/noise.bin\"\n\"self:text\" = \"text/compressible.txt\"\n\
         \"self:medium\" = \"text/medium.bin\"\n\"self:a\" = \"tiny/a.txt\"\n\"self:b\" = \"tiny/b.txt\"\n\
         \"self:empty\" = \"tiny/empty.txt\"\n[client.modules]\n\"self:main\" = \"modules/main.wasm\"\n",
    )
    .ok()?;
    let bytes = build(
        &dir.join("manifest.toml"),
        Target::Client,
        MIN_CHUNK_SIZE,
        true,
    );
    let _ = std::fs::remove_dir_all(dir);
    bytes
}

/// built once per process
fn bases() -> &'static [Base] {
    static BASES: OnceLock<Vec<Base>> = OnceLock::new();
    BASES.get_or_init(|| {
        let basic1 = basic1();
        let candidates: [(&'static str, Option<Vec<u8>>); 8] = [
            (
                "golden_unsigned_server",
                std::fs::read(golden("unsigned.server.tbpk")).ok(),
            ),
            (
                "golden_dev_signed_client",
                std::fs::read(golden("dev_signed.client.tbpk")).ok(),
            ),
            ("rich_dev_signed_client_min", rich_pack()),
            (
                "basic1_unsigned_client_default",
                build(&basic1, Target::Client, DEFAULT_CHUNK_SIZE, false),
            ),
            (
                "basic1_dev_signed_server_default",
                build(&basic1, Target::Server, DEFAULT_CHUNK_SIZE, true),
            ),
            (
                "basic1_dev_signed_client_min",
                build(&basic1, Target::Client, MIN_CHUNK_SIZE, true),
            ),
            (
                "basic1_unsigned_server_min",
                build(&basic1, Target::Server, MIN_CHUNK_SIZE, false),
            ),
            (
                "basic1_dev_signed_server_max",
                build(&basic1, Target::Server, MAX_CHUNK_SIZE, true),
            ),
        ];
        candidates
            .into_iter()
            .filter_map(|(name, bytes)| {
                Some(Base {
                    name,
                    bytes: bytes?,
                })
            })
            .collect()
    })
}

/// the seed packs, named, for the `pack_open` corpus and the regression
/// tests
#[must_use]
pub fn seed_packs() -> Vec<(&'static str, Vec<u8>)> {
    bases().iter().map(|b| (b.name, b.bytes.clone())).collect()
}

/// a pack taken apart into what `pack_read` edits
struct Parts {
    header: CommonHeader,
    manifest: ManifestV1,
    signature: Vec<u8>,
    index: IndexV1,
    data: Vec<u8>,
}

impl Parts {
    fn of(bytes: &[u8]) -> Option<Self> {
        let header = CommonHeader::from_bytes(bytes.first_chunk()?).ok()?;
        let toc = TableOfContents::from_bytes(bytes.get(HEADER_LEN as usize..)?.first_chunk()?);
        let section = |offset: u64, len: u64| bytes.get(offset as usize..(offset + len) as usize);
        let manifest_raw = section(toc.manifest_offset, toc.manifest_len)?;
        Some(Self {
            header,
            manifest: postcard::from_bytes(manifest_raw.get(HEADER_LEN as usize..)?).ok()?,
            signature: section(toc.signature_offset, toc.signature_len)?.to_vec(),
            index: postcard::from_bytes(section(toc.index_offset, toc.index_len)?).ok()?,
            data: section(toc.data_offset, toc.data_len)?.to_vec(),
        })
    }
}

/// a change to one part of a pack, applied before it's put back together
#[derive(Arbitrary, Debug)]
pub enum Edit {
    /// sets a manifest file's size
    FileSize {
        /// which file, modulo the file count
        file: u16,
        /// the new size in bytes
        size: u64,
    },
    /// adds to a manifest file's size, wrapping
    FileSizeAdd {
        /// which file, modulo the file count
        file: u16,
        /// the amount added
        delta: i32,
    },
    /// renames a manifest file
    FilePath {
        /// which file, modulo the file count
        file: u16,
        /// the new path
        path: String,
    },
    /// swaps two manifest files
    SwapFiles {
        /// one file, modulo the file count
        a: u16,
        /// the other file, modulo the file count
        b: u16,
    },
    /// removes a manifest file
    DropFile {
        /// which file, modulo the file count
        file: u16,
    },
    /// duplicates a manifest file
    DupFile {
        /// which file, modulo the file count
        file: u16,
    },
    /// points an asset at another file index
    AssetFile {
        /// which asset, modulo the asset count
        asset: u16,
        /// the file index it now names
        file: u32,
    },
    /// renames an asset
    AssetId {
        /// which asset, modulo the asset count
        asset: u16,
        /// the new id
        id: String,
    },
    /// points a module at another file index
    ModuleFile {
        /// which module, modulo the module count
        module: u16,
        /// the file index it now names
        file: u32,
    },
    /// sets the side the manifest is for
    Target {
        /// the server side if set, else the client
        server: bool,
    },
    /// sets the manifest's realm id
    RealmId(u64),
    /// sets the physics tick rate
    TickRate(u32),
    /// raw bits, so every nan and infinity can come up
    Gravity([u32; 3]),
    /// sets the index's chunk size
    ChunkSize(u32),
    /// sets a chunk's offset in the data section
    ChunkOffset {
        /// which chunk, modulo the chunk count
        chunk: u16,
        /// the new offset
        value: u64,
    },
    /// sets a chunk's stored length
    ChunkStoredLen {
        /// which chunk, modulo the chunk count
        chunk: u16,
        /// the new stored length
        value: u32,
    },
    /// sets a chunk's uncompressed length
    ChunkRawLen {
        /// which chunk, modulo the chunk count
        chunk: u16,
        /// the new uncompressed length
        value: u32,
    },
    /// sets how a chunk says it is compressed
    ChunkCompression {
        /// which chunk, modulo the chunk count
        chunk: u16,
        /// zstd if set, else stored as is
        zstd: bool,
    },
    /// sets one byte of a chunk's hash
    ChunkHashByte {
        /// which chunk, modulo the chunk count
        chunk: u16,
        /// which hash byte, modulo 32
        at: u8,
        /// the new byte
        value: u8,
    },
    /// makes the chunk's hash match whatever bytes it now points at
    ChunkRehash {
        /// which chunk, modulo the chunk count
        chunk: u16,
    },
    /// removes a chunk from the index
    DropChunk {
        /// which chunk, modulo the chunk count
        chunk: u16,
    },
    /// duplicates a chunk in the index
    DupChunk {
        /// which chunk, modulo the chunk count
        chunk: u16,
    },
    /// replaces a chunk's stored bytes, rehashed, with later chunks moved to
    /// fit
    ChunkStored {
        /// which chunk, modulo the chunk count
        chunk: u16,
        /// the new stored bytes
        stored: Vec<u8>,
        /// the uncompressed length it claims
        raw_len: u32,
        /// whether it claims zstd compression
        zstd: bool,
    },
    /// replaces a chunk with `raw` compressed by real zstd, so it verifies
    /// and decompresses but may not fit the files that use it
    ChunkZstd {
        /// which chunk, modulo the chunk count
        chunk: u16,
        /// the bytes compressed into it
        raw: Vec<u8>,
    },
    /// moves where a file's bytes start
    FileLocation {
        /// which file, modulo the file count
        file: u16,
        /// the chunk it now starts in
        first_chunk: u32,
        /// the offset it now starts at in that chunk
        offset_in_chunk: u32,
    },
    /// sets one byte of the data section
    DataByte {
        /// which byte, modulo the data length
        at: u32,
        /// the new byte
        value: u8,
    },
    /// cuts the data section short
    DataTruncate {
        /// the length kept, modulo the data length
        len: u32,
    },
    /// appends bytes to the data section
    DataAppend(Vec<u8>),
    /// sets one byte of the signature section
    SignatureByte {
        /// which byte, modulo the signature length
        at: u16,
        /// the new byte
        value: u8,
    },
    /// replaces the signature section
    SignatureBytes(Vec<u8>),
    /// removes the signature section
    Unsign,
}

/// a change made after the pack is laid out, to the outer header or toc
#[derive(Arbitrary, Debug)]
pub enum Late {
    /// sets the common header's version
    HeaderVersion(u16),
    /// sets the common header's flags
    HeaderFlags(u16),
    /// sets the common header's header length
    HeaderLength(u32),
    /// sets the common header's reserved word
    HeaderReserved(u32),
    /// sets the common header's body length
    HeaderBodyLength(u64),
    /// sets one table of contents field
    Toc {
        /// which field, modulo the field count
        field: u8,
        /// the new value
        value: u64,
    },
    /// adds to one table of contents field, wrapping
    TocAdd {
        /// which field, modulo the field count
        field: u8,
        /// the amount added
        delta: i16,
    },
    /// sets one byte of the finished file
    Byte {
        /// which byte, modulo the file length
        at: u32,
        /// the new byte
        value: u8,
    },
    /// cuts the finished file short
    Truncate {
        /// the length kept, modulo the file length
        len: u32,
    },
}

/// `pack_read`'s input: a base pack, edits, how to repair the checksums after
/// them, and extra ranges to read
#[derive(Arbitrary, Debug)]
pub struct PackReadInput {
    /// which seed pack to start from, modulo the seed count
    pub base: u8,
    /// edits made to the pack's parts before it is put back together
    pub edits: Vec<Edit>,
    /// point the manifest at the edited index (len and hash), so index edits
    /// get past the index hash
    pub fix_index_hash: bool,
    /// sign the edited manifest with the dev certified key, so manifest
    /// edits get past the signature
    pub resign: bool,
    /// edits made to the finished file
    pub late: Vec<Late>,
    /// extra reads: a file (modulo the file count), an offset and a length
    pub ranges: Vec<(u16, u64, u64)>,
}

fn pick<T>(items: &mut [T], i: u16) -> Option<&mut T> {
    let len = items.len();
    if len == 0 {
        return None;
    }
    items.get_mut(usize::from(i) % len)
}

/// the stored bytes of every chunk, in order, for edits that move them
fn stored_chunks(parts: &Parts) -> Vec<Vec<u8>> {
    parts
        .index
        .chunks
        .iter()
        .map(|c| {
            let start = c.offset as usize;
            let end = start.saturating_add(c.stored_len as usize);
            parts.data.get(start..end).map_or_default(<[u8]>::to_vec)
        })
        .collect()
}

/// lays the chunks out end to end again
fn relay_chunks(parts: &mut Parts, stored: Vec<Vec<u8>>) {
    let mut data = Vec::new();
    for (entry, bytes) in parts.index.chunks.iter_mut().zip(stored) {
        entry.offset = data.len() as u64;
        entry.stored_len = bytes.len() as u32;
        data.extend_from_slice(&bytes);
    }
    parts.data = data;
}

fn rehash(parts: &mut Parts, chunk: usize) {
    let data = &parts.data;
    if let Some(entry) = parts.index.chunks.get_mut(chunk) {
        let start = entry.offset as usize;
        let end = start.saturating_add(entry.stored_len as usize);
        if let Some(bytes) = data.get(start..end) {
            entry.hash = blake3::derive_key(CHUNK, bytes);
        }
    }
}

fn apply(parts: &mut Parts, edit: &Edit) {
    let m = &mut parts.manifest;
    let index = &mut parts.index;
    match edit {
        Edit::FileSize { file, size } => {
            if let Some(f) = pick(&mut m.files, *file) {
                f.size = *size;
            }
        }
        Edit::FileSizeAdd { file, delta } => {
            if let Some(f) = pick(&mut m.files, *file) {
                f.size = f.size.wrapping_add_signed(i64::from(*delta));
            }
        }
        Edit::FilePath { file, path } => {
            if let Some(f) = pick(&mut m.files, *file) {
                f.path.clone_from(path);
            }
        }
        Edit::SwapFiles { a, b } => {
            let len = m.files.len();
            if len > 0 {
                m.files.swap(usize::from(*a) % len, usize::from(*b) % len);
            }
        }
        Edit::DropFile { file } => {
            let len = m.files.len();
            if len > 0 {
                m.files.remove(usize::from(*file) % len);
            }
        }
        Edit::DupFile { file } => {
            if let Some(f) = pick(&mut m.files, *file).cloned() {
                m.files.push(f);
            }
        }
        Edit::AssetFile { asset, file } => {
            if let Some(a) = pick(&mut m.assets, *asset) {
                a.file = *file;
            }
        }
        Edit::AssetId { asset, id } => {
            if let Some(a) = pick(&mut m.assets, *asset) {
                a.id.clone_from(id);
            }
        }
        Edit::ModuleFile { module, file } => {
            if let Some(entry) = pick(&mut m.modules, *module) {
                entry.file = *file;
            }
        }
        Edit::Target { server } => {
            m.target = if *server {
                Target::Server
            } else {
                Target::Client
            }
        }
        Edit::RealmId(id) => m.realm_id = *id,
        Edit::TickRate(rate) => m.physics.tick_rate = *rate,
        Edit::Gravity(bits) => m.physics.gravity = bits.map(f32::from_bits),
        Edit::ChunkSize(size) => index.chunk_size = *size,
        Edit::ChunkOffset { chunk, value } => {
            if let Some(c) = pick(&mut index.chunks, *chunk) {
                c.offset = *value;
            }
        }
        Edit::ChunkStoredLen { chunk, value } => {
            if let Some(c) = pick(&mut index.chunks, *chunk) {
                c.stored_len = *value;
            }
        }
        Edit::ChunkRawLen { chunk, value } => {
            if let Some(c) = pick(&mut index.chunks, *chunk) {
                c.raw_len = *value;
            }
        }
        Edit::ChunkCompression { chunk, zstd } => {
            if let Some(c) = pick(&mut index.chunks, *chunk) {
                c.compression = if *zstd {
                    Compression::Zstd
                } else {
                    Compression::None
                };
            }
        }
        Edit::ChunkHashByte { chunk, at, value } => {
            if let Some(c) = pick(&mut index.chunks, *chunk) {
                c.hash[usize::from(*at) % 32] = *value;
            }
        }
        Edit::ChunkRehash { chunk } => {
            let len = index.chunks.len();
            if len > 0 {
                rehash(parts, usize::from(*chunk) % len);
            }
        }
        Edit::DropChunk { chunk } => {
            let len = index.chunks.len();
            if len > 0 {
                index.chunks.remove(usize::from(*chunk) % len);
            }
        }
        Edit::DupChunk { chunk } => {
            if let Some(c) = pick(&mut index.chunks, *chunk).cloned() {
                index.chunks.push(c);
            }
        }
        Edit::ChunkStored {
            chunk,
            stored,
            raw_len,
            zstd,
        } => {
            let len = parts.index.chunks.len();
            if len == 0 {
                return;
            }
            let chunk = usize::from(*chunk) % len;
            let mut all = stored_chunks(parts);
            if let (Some(slot), Some(entry)) =
                (all.get_mut(chunk), parts.index.chunks.get_mut(chunk))
            {
                slot.clone_from(stored);
                entry.raw_len = *raw_len;
                entry.compression = if *zstd {
                    Compression::Zstd
                } else {
                    Compression::None
                };
            }
            relay_chunks(parts, all);
            rehash(parts, chunk);
        }
        Edit::ChunkZstd { chunk, raw } => {
            let len = parts.index.chunks.len();
            let Ok(compressed) = zstd::bulk::compress(raw, 1) else {
                return;
            };
            if len == 0 || raw.is_empty() {
                return;
            }
            let chunk = usize::from(*chunk) % len;
            let mut all = stored_chunks(parts);
            if let (Some(slot), Some(entry)) =
                (all.get_mut(chunk), parts.index.chunks.get_mut(chunk))
            {
                *slot = compressed;
                entry.raw_len = raw.len() as u32;
                entry.compression = Compression::Zstd;
            }
            relay_chunks(parts, all);
            rehash(parts, chunk);
        }
        Edit::FileLocation {
            file,
            first_chunk,
            offset_in_chunk,
        } => {
            if let Some(l) = pick(&mut index.files, *file) {
                l.first_chunk = *first_chunk;
                l.offset_in_chunk = *offset_in_chunk;
            }
        }
        Edit::DataByte { at, value } => {
            let len = parts.data.len().max(1);
            if let Some(b) = parts.data.get_mut(*at as usize % len) {
                *b = *value;
            }
        }
        Edit::DataTruncate { len } => {
            let len = (*len as usize).min(parts.data.len());
            parts.data.truncate(len);
        }
        Edit::DataAppend(bytes) => parts.data.extend_from_slice(bytes),
        Edit::SignatureByte { at, value } => {
            if let Some(b) = pick(&mut parts.signature, *at) {
                *b = *value;
            }
        }
        Edit::SignatureBytes(bytes) => parts.signature.clone_from(bytes),
        Edit::Unsign => parts.signature.clear(),
    }
}

const fn toc_field(toc: &mut TableOfContents, field: u8) -> &mut u64 {
    match field % 8 {
        0 => &mut toc.manifest_offset,
        1 => &mut toc.manifest_len,
        2 => &mut toc.signature_offset,
        3 => &mut toc.signature_len,
        4 => &mut toc.index_offset,
        5 => &mut toc.index_len,
        6 => &mut toc.data_offset,
        _ => &mut toc.data_len,
    }
}

/// puts the edited parts back together the way the writer lays them out,
/// then applies the late edits
fn assemble(mut parts: Parts, input: &PackReadInput) -> Option<Vec<u8>> {
    let index = postcard::to_allocvec(&parts.index).ok()?;
    if input.fix_index_hash {
        parts.manifest.index = IndexRef {
            len: index.len() as u64,
            hash: blake3::derive_key(INDEX, &index),
        };
    }
    let manifest = TbManifest::encode(parts.manifest).ok()?.raw;
    if input.resign {
        let key = signer_key();
        let cert = certify(
            &SigningKey::from_bytes(&DEV_ROOT_SEED),
            Purpose::Pack,
            key.verifying_key().to_bytes(),
        );
        let signature = key.sign(&pack_digest(&manifest)).to_bytes();
        parts.signature = TbSignature::new(SignatureV1::new(cert, signature))
            .ok()?
            .to_bytes()
            .ok()?;
    }

    let manifest_offset = u64::from(HEADER_LEN) + TOC_LEN;
    let signature_offset = manifest_offset + manifest.len() as u64;
    let index_offset = signature_offset + parts.signature.len() as u64;
    let data_offset = index_offset + index.len() as u64;
    let mut toc = TableOfContents {
        manifest_offset,
        manifest_len: manifest.len() as u64,
        signature_offset,
        signature_len: parts.signature.len() as u64,
        index_offset,
        index_len: index.len() as u64,
        data_offset,
        data_len: parts.data.len() as u64,
    };
    let mut header = parts.header;
    header.body_length = data_offset + parts.data.len() as u64 - u64::from(HEADER_LEN);
    for late in &input.late {
        match late {
            Late::HeaderVersion(v) => header.version = *v,
            Late::HeaderFlags(v) => header.flags = *v,
            Late::HeaderLength(v) => header.header_length = *v,
            Late::HeaderReserved(v) => header.reserved = *v,
            Late::HeaderBodyLength(v) => header.body_length = *v,
            Late::Toc { field, value } => *toc_field(&mut toc, *field) = *value,
            Late::TocAdd { field, delta } => {
                let f = toc_field(&mut toc, *field);
                *f = f.wrapping_add_signed(i64::from(*delta));
            }
            Late::Byte { .. } | Late::Truncate { .. } => {}
        }
    }

    let mut out = header.to_bytes().to_vec();
    out.extend_from_slice(&toc.to_bytes());
    for section in [&manifest[..], &parts.signature, &index, &parts.data] {
        out.extend_from_slice(section);
    }
    for late in &input.late {
        match late {
            Late::Byte { at, value } => {
                let len = out.len();
                if let Some(b) = out.get_mut(*at as usize % len.max(1)) {
                    *b = *value;
                }
            }
            Late::Truncate { len } => {
                let len = (*len as usize).min(out.len());
                out.truncate(len);
            }
            _ => {}
        }
    }
    Some(out)
}

/// `pack_read`: a base pack, edited, then opened and read
pub fn pack_read(input: &PackReadInput) {
    let bases = bases();
    let Some(base) = bases.get(usize::from(input.base) % bases.len().max(1)) else {
        return;
    };
    let Some(mut parts) = Parts::of(&base.bytes) else {
        panic!("base pack `{}` doesn't take apart", base.name);
    };
    for edit in &input.edits {
        apply(&mut parts, edit);
    }
    let Some(bytes) = assemble(parts, input) else {
        return;
    };
    if let Some(archive) = open_every_config(&bytes, Target::Client) {
        read_everything(&bytes, &archive, &input.ranges);
    }
}

// pack_sections

/// `pack_sections`: the first byte picks a decoder, the second a config or
/// base, the rest is its input
pub fn pack_sections(data: &[u8]) {
    let [which, pick_byte, rest @ ..] = data else {
        return;
    };
    let bases = bases();
    let base = bases
        .get(usize::from(*pick_byte) % bases.len().max(1))
        .and_then(|b| Parts::of(&b.bytes).map(|p| (b, p)));
    let cfg = config(CONFIGS[usize::from(*pick_byte) % 4]);
    match which % 7 {
        // the common header, with the expected magic, versions and length
        // taken from the input too
        0 => {
            let mut header = [0u8; HEADER_LEN as usize];
            let have = rest.len().min(header.len());
            header[..have].copy_from_slice(&rest[..have]);
            let magic =
                [MagicValue::TBPK, MagicValue::TBMN, MagicValue::TBSG][usize::from(*pick_byte) % 3];
            let file_len = rest
                .get(24..32)
                .and_then(|b| b.try_into().ok())
                .map_or(rest.len() as u64, u64::from_le_bytes);
            let low = u16::from(*pick_byte >> 4);
            if let Ok(h) = CommonHeader::read_checked(
                &header,
                magic,
                low..=TBPK_CURRENT_VERSION.max(low),
                file_len,
            ) {
                assert_eq!(h.magic, magic);
                assert_eq!(u64::from(h.header_length) + h.body_length, file_len);
            }
        }
        // the table of contents against a file length from the input
        1 => {
            let Some(toc) = rest.first_chunk::<{ TOC_LEN as usize }>() else {
                return;
            };
            let toc = TableOfContents::from_bytes(toc);
            let file_len = rest
                .get(64..72)
                .and_then(|b| b.try_into().ok())
                .map_or(0, u64::from_le_bytes);
            let toc_end = u64::from(HEADER_LEN) + TOC_LEN;
            if check_toc(&toc, toc_end, file_len).is_ok() {
                assert_eq!(toc.manifest_offset, toc_end);
                assert_eq!(toc.data_offset + toc.data_len, file_len);
            }
        }
        // a whole .tbman, header and all
        2 => {
            let target = if pick_byte & 1 == 0 {
                Target::Client
            } else {
                Target::Server
            };
            if let Ok(manifest) = decode_manifest(rest, target) {
                assert_eq!(manifest.target, target);
                round_trips(&manifest, &rest[HEADER_LEN as usize..]);
            }
        }
        // a manifest body, decoded then checked
        3 => {
            if let Ok(manifest) = decode_exact::<ManifestV1>("manifest", rest) {
                round_trips(&manifest, rest);
                let _ = check_manifest(&manifest, manifest.target);
            }
        }
        // an index body, checked against a base pack's manifest
        4 => {
            let Some((_, parts)) = base else {
                return;
            };
            if let Ok(index) = decode_exact::<IndexV1>("index", rest) {
                round_trips(&index, rest);
                let data_len = parts.data.len() as u64;
                if let Ok(starts) = check_index(&index, &parts.manifest, data_len) {
                    assert_eq!(starts.len(), index.chunks.len() + 1);
                }
            }
        }
        // a .tbsig over a base pack's manifest, under one of the configs
        5 => {
            let Some((_, parts)) = base else {
                return;
            };
            let Ok(manifest) = TbManifest::encode(parts.manifest) else {
                return;
            };
            if let Ok(signature) = verify_pack_signature(rest, &manifest.raw, &cfg) {
                // only the dev root can have certified it, and only when it's
                // trusted
                assert!(*cfg.get_trust_dev_root(), "verified with no root trusted");
                let header = section_header(rest, MagicValue::TBSG, 1..=TBSIG_CURRENT_VERSION);
                assert!(header.is_ok());
                let _ = signature;
            }
        }
        // a .tbsig over a .tbman, both from the input
        _ => {
            let split = usize::from(*pick_byte) * 2;
            let (sig, manifest) = rest.split_at(split.min(rest.len()));
            if verify_pack_signature(sig, manifest, &cfg).is_ok() {
                assert!(*cfg.get_trust_dev_root(), "verified with no root trusted");
                let _ = section_header(manifest, MagicValue::TBMN, 1..=TBMAN_CURRENT_VERSION);
            }
        }
    }
}

/// a value decoded from `bytes` encodes back to exactly `bytes`. if postcard
/// accepted a non canonical encoding, two byte strings would mean one value
fn round_trips<T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug>(
    value: &T,
    bytes: &[u8],
) {
    if let Ok(encoded) = postcard::to_allocvec(value) {
        assert!(
            encoded == bytes,
            "a non canonical encoding decoded to {value:?}"
        );
    }
}

/// the seed inputs for `pack_sections`: each decoder fed the matching section
/// of every base pack
pub fn seed_sections() -> Vec<(String, Vec<u8>)> {
    let mut seeds = Vec::new();
    for (b, base) in bases().iter().enumerate() {
        let bytes = &base.bytes;
        let Some(toc) = bytes
            .get(24..88)
            .and_then(|t| t.first_chunk())
            .map(TableOfContents::from_bytes)
        else {
            continue;
        };
        let section = |offset: u64, len: u64| {
            bytes
                .get(offset as usize..(offset + len) as usize)
                .unwrap_or_default()
                .to_vec()
        };
        let manifest = section(toc.manifest_offset, toc.manifest_len);
        let signature = section(toc.signature_offset, toc.signature_len);
        let index = section(toc.index_offset, toc.index_len);
        let b = b as u8;
        let mut toc_input = bytes.get(24..88).unwrap_or_default().to_vec();
        toc_input.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        let inputs: [(u8, Vec<u8>); 7] = [
            (0, bytes.get(..32).unwrap_or_default().to_vec()),
            (1, toc_input),
            (2, manifest.clone()),
            (3, manifest.get(24..).unwrap_or_default().to_vec()),
            (4, index),
            (5, signature.clone()),
            (6, [signature.clone(), manifest].concat()),
        ];
        for (which, input) in inputs {
            let pick = if which == 6 {
                (signature.len() / 2) as u8
            } else {
                b
            };
            let mut seed = vec![which, pick];
            seed.extend_from_slice(&input);
            seeds.push((format!("{}_{which}", base.name), seed));
        }
    }
    seeds
}

/// `pack_read` seeds: each base with no edits, re-signed, and with its index
/// hash fixed
#[must_use]
pub fn seed_reads() -> Vec<(String, Vec<u8>)> {
    let mut seeds = Vec::new();
    for (b, base) in bases().iter().enumerate() {
        // arbitrary reads fields in order: base, then the edits vec (empty
        // when the input runs out), then the bools
        seeds.push((format!("{}_plain", base.name), vec![b as u8]));
        seeds.push((format!("{}_fixed", base.name), vec![b as u8, 0, 1, 1]));
    }
    seeds
}

#[cfg(test)]
mod tests {
    use super::*;

    fn regressions(target: &str) -> Vec<(String, Vec<u8>)> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../fuzz/regressions")
            .join(target);
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return Vec::new();
        };
        let mut files: Vec<(String, Vec<u8>)> = entries
            .filter_map(Result::ok)
            .map(|e| {
                (
                    e.file_name().to_string_lossy().into_owned(),
                    std::fs::read(e.path()).unwrap(),
                )
            })
            .collect();
        files.sort();
        files
    }

    #[test]
    fn every_base_pack_builds_and_reads() {
        let bases = bases();
        assert_eq!(
            bases.len(),
            8,
            "{:?}",
            bases.iter().map(|b| b.name).collect::<Vec<_>>()
        );
        for base in bases {
            let archive = open_every_config(&base.bytes, Target::Client)
                .unwrap_or_else(|| panic!("{}", base.name));
            read_everything(
                &base.bytes,
                &archive,
                &[(0, 0, 1), (1, 1, 2), (u16::MAX, 0, 0)],
            );
        }
    }

    #[test]
    fn seeds_run_clean() {
        for (_, seed) in seed_packs() {
            pack_open(&seed);
        }
        for (_, seed) in seed_sections() {
            pack_sections(&seed);
        }
        for (_, seed) in seed_reads() {
            if let Ok(input) =
                PackReadInput::arbitrary_take_rest(arbitrary::Unstructured::new(&seed))
            {
                pack_read(&input);
            }
        }
    }

    #[test]
    fn pack_open_regressions_stay_fixed() {
        for (name, input) in regressions("pack_open") {
            eprintln!("replaying pack_open/{name}");
            pack_open(&input);
        }
    }

    #[test]
    fn pack_read_regressions_stay_fixed() {
        for (name, input) in regressions("pack_read") {
            eprintln!("replaying pack_read/{name}");
            if let Ok(input) =
                PackReadInput::arbitrary_take_rest(arbitrary::Unstructured::new(&input))
            {
                pack_read(&input);
            }
        }
    }

    #[test]
    fn pack_sections_regressions_stay_fixed() {
        for (name, input) in regressions("pack_sections") {
            eprintln!("replaying pack_sections/{name}");
            pack_sections(&input);
        }
    }

    /// writes the seed corpora into `fuzz/corpus/pack_*`. run by hand
    #[test]
    #[ignore = "writes fuzz/corpus, run by hand before fuzzing"]
    fn write_fuzz_seeds() {
        let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../fuzz/corpus");
        let write = |target: &str, name: &str, bytes: &[u8]| {
            let dir = corpus.join(target);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(format!("seed_{name}")), bytes).unwrap();
        };
        for (name, bytes) in seed_packs() {
            write("pack_open", name, &bytes);
        }
        for (name, bytes) in seed_sections() {
            write("pack_sections", &name, &bytes);
        }
        for (name, bytes) in seed_reads() {
            write("pack_read", &name, &bytes);
        }
    }
}
