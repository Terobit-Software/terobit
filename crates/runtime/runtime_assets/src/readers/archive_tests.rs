//! `TbpkArchive` tests: packs built by the real writer read back byte for
//! byte, one test per rejection, and random corruption that must only ever
//! produce errors

#![allow(
    clippy::cast_possible_truncation,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]
#![allow(clippy::type_complexity, reason = "one-off tables of test cases")]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ed25519_dalek::SigningKey;
use runtime_consts::integrity::CHUNK;
use runtime_consts::pack::{
    CHUNK_CACHE_BYTES, DEFAULT_CHUNK_SIZE, HEADER_LEN, MAX_CHUNK_SIZE, MAX_MANIFEST_LEN,
    MAX_SIGNATURE_LEN, MIN_CHUNK_SIZE, TOC_LEN,
};

use super::*;
use crate::RevokedKeys;
use crate::pack::insecure_dev_root::{DEV_ROOT_PUBLIC_KEY, DEV_ROOT_SEED};
use crate::pack::writers::{PackSigner, PackWriter, certify};
use crate::pack::{
    AssetEntry, Certificate, ChunkEntry, FileEntry, FileLocation, IndexRef, Purpose, TbManifest,
    TbSignature, key_id, pack_digest,
};
use ed25519_dalek::Signer as _;
use runtime_consts::integrity::ROOT_PUBLIC_KEYS;

static NEXT: AtomicU64 = AtomicU64::new(0);

/// a unique path in the temp dir, deleted (file or dir) when dropped
struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        Self(std::env::temp_dir().join(format!(
            "terobit_archive_{}_{}_{name}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )))
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
        let _ = std::fs::remove_file(&self.0);
    }
}

/// deterministic noise, so failures reproduce
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    fn bytes(&mut self, len: usize) -> Vec<u8> {
        (0..len).map(|_| self.next() as u8).collect()
    }
}

fn basic1() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/examples/source_to_tbpk/basic1/manifest.toml")
}

/// an empty wasm module, which the writer's import check accepts
const EMPTY_WASM: &[u8] = b"\0asm\x01\0\0\0";

/// a dev directory with every shape of file the reader has to handle: noise
/// that won't compress, text that will, a small file bigger than 64 KiB (so
/// it spans chunks at that chunk size), tiny files sharing a chunk, an empty
/// file, and a module
fn rich_dir() -> Temp {
    let dir = Temp::new("rich");
    let mut rng = Rng(0x5eed);
    let text: Vec<u8> = b"the quick brown fox jumps over the lazy dog\n"
        .iter()
        .copied()
        .cycle()
        .take(200 * 1024)
        .collect();
    let files: [(&str, Vec<u8>); 7] = [
        ("big/noise.bin", rng.bytes(300 * 1024)),
        ("text/compressible.txt", text),
        ("text/medium.bin", rng.bytes(100 * 1024)),
        ("tiny/a.txt", b"alpha".to_vec()),
        ("tiny/b.txt", rng.bytes(3000)),
        ("tiny/empty.txt", Vec::new()),
        ("modules/main.wasm", EMPTY_WASM.to_vec()),
    ];
    for (path, bytes) in &files {
        let full = dir.0.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, bytes).unwrap();
    }
    std::fs::write(
        dir.0.join("manifest.toml"),
        "realm_id = 1\nowner_id = 1\npack_version = 1\naccess = \"free\"\n\
         [assets]\n\
         \"self:noise\" = \"big/noise.bin\"\n\
         \"self:text\" = \"text/compressible.txt\"\n\
         \"self:medium\" = \"text/medium.bin\"\n\
         \"self:a\" = \"tiny/a.txt\"\n\
         \"self:b\" = \"tiny/b.txt\"\n\
         \"self:empty\" = \"tiny/empty.txt\"\n\
         [client.modules]\n\"self:main\" = \"modules/main.wasm\"\n\
         [server.modules]\n\"self:main\" = \"modules/main.wasm\"\n",
    )
    .unwrap();
    dir
}

/// the key every signed test pack is signed with
fn signing_key() -> SigningKey {
    SigningKey::from_bytes(&[7; 32])
}

fn dev_root() -> SigningKey {
    SigningKey::from_bytes(&DEV_ROOT_SEED)
}

/// `signing_key`, certified for packs by the dev root
fn signer() -> PackSigner {
    let key = signing_key();
    let cert = certify(&dev_root(), Purpose::Pack, key.verifying_key().to_bytes());
    PackSigner::new(key, cert).unwrap()
}

/// builds a pack with the real writer and returns its bytes
fn build(manifest: &Path, target: Target, chunk_size: u32, signed: bool) -> Vec<u8> {
    let mut writer = PackWriter::new().with_chunk_size(chunk_size).unwrap();
    if signed {
        writer = writer.with_signer(signer());
    }
    writer.load_manifest(manifest).unwrap();
    writer.build_tbpk(target).unwrap();
    let out = Temp::new("built.tbpk");
    writer.write_tbpk_out(&out.0).unwrap();
    std::fs::read(&out.0).unwrap()
}

/// a small pack with None and Zstd chunks, files spanning chunks, an empty
/// file and a module. built once per test process
fn rich_client() -> Vec<u8> {
    let dir = rich_dir();
    build(
        &dir.0.join("manifest.toml"),
        Target::Client,
        MIN_CHUNK_SIZE,
        false,
    )
}

/// a config that trusts the dev root, like `--dev`. the default config,
/// which trusts only `ROOT_PUBLIC_KEYS`, has its own tests
fn config(allow_unsigned: bool) -> RuntimePackConfig {
    let mut config = RuntimePackConfig::default();
    config.set_allow_unsigned(allow_unsigned);
    config.set_trust_dev_root(true);
    config
}

/// an archive opened from bytes. the file lives as long as this does
struct Opened {
    result: Result<TbpkArchive, PackReadError>,
    _file: Temp,
}

fn open_with(bytes: &[u8], target: Target, allow_unsigned: bool) -> Opened {
    let file = Temp::new("pack.tbpk");
    std::fs::write(&file.0, bytes).unwrap();
    Opened {
        result: TbpkArchive::open(&file.0, target, &config(allow_unsigned)),
        _file: file,
    }
}

fn open(bytes: &[u8]) -> Opened {
    open_with(bytes, Target::Client, true)
}

/// the error opening `bytes` as a client pack, panics if it opens
fn open_err(bytes: &[u8]) -> PackReadError {
    match open(bytes).result {
        Ok(archive) => panic!("expected an error, opened {archive:?}"),
        Err(e) => e,
    }
}

fn report(e: &PackReadError) -> String {
    snafu::Report::from_error(e).to_string()
}

/// checks every file in the manifest reads back as the bytes under `root`
fn assert_reads_back(archive: &TbpkArchive, root: &Path) {
    for entry in &archive.manifest().files {
        let expected = std::fs::read(root.join(&entry.path)).unwrap();
        match archive.read_file(&entry.path) {
            Ok(bytes) => assert!(bytes == expected, "`{}` read back wrong", entry.path),
            Err(e) => panic!("`{}`: {}", entry.path, report(&e)),
        }
    }
}

// round trips

fn round_trip(manifest: &Path, chunk_size: u32, signed: bool) {
    let root = manifest.parent().unwrap();
    for target in [Target::Client, Target::Server] {
        let bytes = build(manifest, target, chunk_size, signed);
        let opened = open_with(&bytes, target, !signed);
        let archive = match &opened.result {
            Ok(archive) => archive,
            Err(e) => panic!("{target:?}: {}", report(e)),
        };
        assert_eq!(archive.signature().is_some(), signed);
        assert_eq!(archive.index().chunk_size, chunk_size);
        assert_reads_back(archive, root);
    }
}

#[test]
fn basic1_reads_back_at_the_default_chunk_size() {
    round_trip(&basic1(), DEFAULT_CHUNK_SIZE, false);
}

#[test]
fn basic1_reads_back_at_the_smallest_chunk_size() {
    round_trip(&basic1(), MIN_CHUNK_SIZE, false);
}

#[test]
fn signed_basic1_reads_back_without_allow_unsigned() {
    round_trip(&basic1(), DEFAULT_CHUNK_SIZE, true);
}

#[test]
fn rich_pack_reads_back_at_both_chunk_sizes() {
    let dir = rich_dir();
    let manifest = dir.0.join("manifest.toml");
    round_trip(&manifest, MIN_CHUNK_SIZE, false);
    round_trip(&manifest, DEFAULT_CHUNK_SIZE, false);
}

/// the round trips above only prove something if the packs have the shapes
/// they're meant to
#[test]
fn rich_pack_covers_every_file_shape() {
    let bytes = rich_client();
    let opened = open(&bytes);
    let archive = opened.result.as_ref().unwrap();
    let index = archive.index();
    let manifest = archive.manifest();

    assert!(
        index
            .chunks
            .iter()
            .any(|c| c.compression == Compression::None)
    );
    assert!(
        index
            .chunks
            .iter()
            .any(|c| c.compression == Compression::Zstd)
    );
    assert!(manifest.files.iter().any(|f| f.size == 0), "no empty file");
    assert!(
        manifest
            .files
            .iter()
            .any(|f| f.size > u64::from(index.chunk_size)),
        "no file larger than a chunk"
    );
    // a file that starts partway into a chunk and runs into the next one
    let spans = manifest.files.iter().zip(&index.files).any(|(f, l)| {
        let first = &index.chunks[l.first_chunk as usize];
        f.size > 0 && u64::from(l.offset_in_chunk) + f.size > u64::from(first.raw_len)
    });
    assert!(spans, "no file spans chunks");
}

#[test]
fn basic1_has_a_file_larger_than_the_default_chunk() {
    let bytes = build(&basic1(), Target::Client, DEFAULT_CHUNK_SIZE, false);
    let opened = open(&bytes);
    let archive = opened.result.as_ref().unwrap();
    assert!(
        archive
            .manifest()
            .files
            .iter()
            .any(|f| f.size > u64::from(DEFAULT_CHUNK_SIZE))
    );
}

#[test]
fn read_range_matches_slices_of_the_file() {
    let dir = rich_dir();
    let bytes = build(
        &dir.0.join("manifest.toml"),
        Target::Client,
        MIN_CHUNK_SIZE,
        false,
    );
    let opened = open(&bytes);
    let archive = opened.result.as_ref().unwrap();
    let mut rng = Rng(42);
    for (file, entry) in archive.manifest().files.iter().enumerate() {
        let whole = std::fs::read(dir.0.join(&entry.path)).unwrap();
        for _ in 0..20 {
            let start = rng.below(whole.len() + 1);
            let len = rng.below(whole.len() - start + 1);
            let got = archive
                .read_range(file, start as u64, len as u64)
                .unwrap_or_else(|e| panic!("{}", report(&e)));
            assert!(
                got == whole[start..start + len],
                "`{}` {start}..+{len}",
                entry.path
            );
        }
    }
}

#[test]
fn dev_root_signed_basic1_opens_with_its_verified_signature() {
    let bytes = build(&basic1(), Target::Client, DEFAULT_CHUNK_SIZE, true);
    let opened = open_with(&bytes, Target::Client, false);
    let archive = match &opened.result {
        Ok(archive) => archive,
        Err(e) => panic!("{}", report(e)),
    };
    let signature = archive.signature().unwrap();
    assert_eq!(
        signature.cert().public_key(),
        signing_key().verifying_key().as_bytes()
    );
    assert_eq!(
        signature.cert().root_key_id(),
        &key_id(&DEV_ROOT_PUBLIC_KEY)
    );
    assert_reads_back(archive, basic1().parent().unwrap());
}

// reading files

#[test]
fn unknown_path_is_file_not_found() {
    let bytes = rich_client();
    let opened = open(&bytes);
    let archive = opened.result.as_ref().unwrap();
    let err = archive.read_file("nope.txt").err();
    assert!(
        matches!(&err, Some(PackReadError::FileNotFound { path }) if path == "nope.txt"),
        "{err:?}"
    );
}

#[test]
fn bad_file_index_and_range_are_rejected() {
    let bytes = rich_client();
    let opened = open(&bytes);
    let archive = opened.result.as_ref().unwrap();
    let files = archive.manifest().files.len();

    let err = archive.read_range(files, 0, 0).err();
    assert!(
        matches!(err, Some(PackReadError::NoSuchFile { file, .. }) if file == files),
        "{err:?}"
    );

    let size = archive.manifest().files[0].size;
    for (offset, len) in [(0, size + 1), (size, 1), (1, u64::MAX)] {
        let err = archive.read_range(0, offset, len).err();
        assert!(
            matches!(err, Some(PackReadError::RangeOutOfFile { .. })),
            "{offset}+{len}: {err:?}"
        );
    }
    assert!(archive.read_range(0, size, 0).is_ok_and(|b| b.is_empty()));
}

#[test]
fn flipped_chunk_byte_is_a_hash_mismatch() {
    let bytes = rich_client();
    let toc = toc_of(&bytes);
    let opened = open(&bytes);
    let archive = opened.result.as_ref().unwrap();
    // every file whose first chunk holds the flipped byte must fail
    for (chunk, entry) in archive.index().chunks.iter().enumerate() {
        let mut bad = bytes.clone();
        bad[(toc.data_offset + entry.offset) as usize] ^= 0x01;
        let opened = open(&bad);
        let archive = opened.result.as_ref().unwrap();
        let file = archive
            .index()
            .files
            .iter()
            .zip(&archive.manifest().files)
            .position(|(l, f)| {
                f.size > 0 && l.first_chunk as usize == chunk && l.offset_in_chunk == 0
            });
        let Some(file) = file else { continue };
        let path = archive.manifest().files[file].path.clone();
        let err = archive.read_file(&path).err();
        assert!(
            matches!(err, Some(PackReadError::ChunkHashMismatch { chunk: c, .. }) if c == chunk),
            "chunk {chunk}: {err:?}"
        );
    }
}

#[test]
fn file_shrinking_after_open_is_a_read_error() {
    let bytes = rich_client();
    let file = Temp::new("shrinks.tbpk");
    std::fs::write(&file.0, &bytes).unwrap();
    let archive = TbpkArchive::open(&file.0, Target::Client, &config(true)).unwrap();
    let toc = archive.toc().clone();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&file.0)
        .unwrap()
        .set_len(toc.data_offset)
        .unwrap();
    let path = archive
        .manifest()
        .files
        .iter()
        .find(|f| f.size > 0)
        .unwrap()
        .path
        .clone();
    let err = archive.read_file(&path).err();
    assert!(
        matches!(err, Some(PackReadError::ReadChunk { .. })),
        "{err:?}"
    );
}

/// a client pack of one `a.bin` file of `size` bytes in one chunk
fn one_chunk_pack(compression: Compression, stored: Vec<u8>, raw_len: u32, size: u64) -> Vec<u8> {
    let parts = Parts {
        manifest: ManifestV1 {
            target: Target::Client,
            realm_id: 1,
            owner_id: 1,
            access: crate::pack::Access::Free,
            pack_version: 1,
            physics: crate::pack::PhysicsV1::default(),
            files: vec![FileEntry {
                path: "a.bin".into(),
                size,
            }],
            assets: vec![AssetEntry {
                id: "self:a".into(),
                file: 0,
            }],
            modules: Vec::new(),
            index: IndexRef {
                len: 0,
                hash: [0; 32],
            },
        },
        signature: Vec::new(),
        index: IndexV1 {
            chunk_size: MIN_CHUNK_SIZE * 4,
            chunks: vec![ChunkEntry {
                offset: 0,
                stored_len: stored.len() as u32,
                raw_len,
                compression,
                hash: blake3::derive_key(CHUNK, &stored),
            }],
            files: vec![FileLocation {
                first_chunk: 0,
                offset_in_chunk: 0,
            }],
        },
        data: stored,
    };
    parts.assemble()
}

fn read_a(bytes: &[u8]) -> Result<Vec<u8>, PackReadError> {
    let opened = open(bytes);
    match &opened.result {
        Ok(archive) => archive.read_file("a.bin"),
        Err(e) => panic!("{}", report(e)),
    }
}

#[test]
fn synthetic_zstd_chunk_reads_back() {
    let raw = vec![7u8; 100_000];
    let frame = zstd::bulk::compress(&raw, 5).unwrap();
    let bytes = one_chunk_pack(Compression::Zstd, frame, 100_000, 100_000);
    assert!(read_a(&bytes).is_ok_and(|b| b == raw));
}

#[test]
fn zstd_chunk_that_inflates_past_raw_len_is_rejected() {
    let frame = zstd::bulk::compress(&vec![7u8; 100_000], 5).unwrap();
    let bytes = one_chunk_pack(Compression::Zstd, frame, 90_000, 90_000);
    let err = read_a(&bytes).err();
    assert!(
        matches!(
            &err,
            Some(PackReadError::DecompressedLen { raw_len: 90_000, actual, .. }) if *actual > 90_000
        ) || matches!(
            &err,
            Some(PackReadError::Decompress {
                raw_len: 90_000,
                ..
            })
        ),
        "{err:?}"
    );
}

#[test]
fn zstd_chunk_that_inflates_short_of_raw_len_is_rejected() {
    let frame = zstd::bulk::compress(&vec![7u8; 100_000], 5).unwrap();
    let bytes = one_chunk_pack(Compression::Zstd, frame, 110_000, 110_000);
    let err = read_a(&bytes).err();
    assert!(
        matches!(
            err,
            Some(PackReadError::DecompressedLen {
                raw_len: 110_000,
                actual: 100_000,
                ..
            })
        ),
        "{err:?}"
    );
}

#[test]
fn zstd_chunk_that_isnt_zstd_is_rejected() {
    let bytes = one_chunk_pack(Compression::Zstd, b"not zstd at all".to_vec(), 1000, 1000);
    let err = read_a(&bytes).err();
    assert!(
        matches!(err, Some(PackReadError::Decompress { .. })),
        "{err:?}"
    );
}

// building bad packs

fn toc_of(bytes: &[u8]) -> TableOfContents {
    TableOfContents::from_bytes(bytes[24..88].try_into().unwrap())
}

fn with_toc(bytes: &[u8], edit: impl FnOnce(&mut TableOfContents)) -> Vec<u8> {
    let mut toc = toc_of(bytes);
    edit(&mut toc);
    let mut out = bytes.to_vec();
    out[24..88].copy_from_slice(&toc.to_bytes());
    out
}

/// a pack taken apart, to put back together with changes
struct Parts {
    manifest: ManifestV1,
    signature: Vec<u8>,
    index: IndexV1,
    data: Vec<u8>,
}

impl Parts {
    fn of(bytes: &[u8]) -> Self {
        let toc = toc_of(bytes);
        let section = |offset: u64, len: u64| &bytes[offset as usize..(offset + len) as usize];
        Self {
            manifest: postcard::from_bytes(&section(toc.manifest_offset, toc.manifest_len)[24..])
                .unwrap(),
            signature: section(toc.signature_offset, toc.signature_len).to_vec(),
            index: postcard::from_bytes(section(toc.index_offset, toc.index_len)).unwrap(),
            data: section(toc.data_offset, toc.data_len).to_vec(),
        }
    }

    /// encodes the index, points the manifest at it, and lays the sections
    /// out the way the writer does
    fn assemble(self) -> Vec<u8> {
        let index = postcard::to_allocvec(&self.index).unwrap();
        self.assemble_with_index(&index)
    }

    fn assemble_with_index(mut self, index: &[u8]) -> Vec<u8> {
        self.manifest.index = IndexRef {
            len: index.len() as u64,
            hash: blake3::derive_key(INDEX, index),
        };
        let manifest = TbManifest::encode(self.manifest).unwrap().raw;
        lay_out(&manifest, &self.signature, index, &self.data)
    }
}

/// header, table of contents and sections, with no gaps
fn lay_out(manifest: &[u8], signature: &[u8], index: &[u8], data: &[u8]) -> Vec<u8> {
    let manifest_offset = u64::from(HEADER_LEN) + TOC_LEN;
    let signature_offset = manifest_offset + manifest.len() as u64;
    let index_offset = signature_offset + signature.len() as u64;
    let data_offset = index_offset + index.len() as u64;
    let toc = TableOfContents {
        manifest_offset,
        manifest_len: manifest.len() as u64,
        signature_offset,
        signature_len: signature.len() as u64,
        index_offset,
        index_len: index.len() as u64,
        data_offset,
        data_len: data.len() as u64,
    };
    let body_len = data_offset + data.len() as u64 - u64::from(HEADER_LEN);
    let mut out = CommonHeader::new(MagicValue::TBPK, 1, body_len)
        .to_bytes()
        .to_vec();
    out.extend_from_slice(&toc.to_bytes());
    for section in [manifest, signature, index, data] {
        out.extend_from_slice(section);
    }
    out
}

fn edited(edit: impl FnOnce(&mut Parts)) -> Vec<u8> {
    let mut parts = Parts::of(&rich_client());
    edit(&mut parts);
    parts.assemble()
}

#[test]
fn reassembling_an_unchanged_pack_is_identical() {
    let bytes = rich_client();
    assert!(Parts::of(&bytes).assemble() == bytes);
}

// header and table of contents

#[test]
fn missing_file_is_an_open_error() {
    let missing = Temp::new("missing.tbpk");
    let err = TbpkArchive::open(&missing.0, Target::Client, &config(true)).err();
    assert!(matches!(err, Some(PackReadError::Open { .. })), "{err:?}");
}

#[test]
fn wrong_magic_is_a_header_error() {
    let mut bytes = rich_client();
    bytes[0..4].copy_from_slice(b"TBMN");
    let err = open_err(&bytes);
    assert!(
        matches!(
            &err,
            PackReadError::Header {
                source: HeaderReadError::WrongMagic { .. },
                ..
            }
        ),
        "{err:?}"
    );
}

/// the offsets where one section ends and the next begins, plus a few odd
/// ones
fn boundaries(bytes: &[u8]) -> Vec<usize> {
    let toc = toc_of(bytes);
    let mut cuts = vec![
        0,
        1,
        23,
        24,
        87,
        88,
        toc.signature_offset as usize,
        toc.index_offset as usize,
        toc.data_offset as usize,
        bytes.len() - 1,
    ];
    let opened = open(bytes);
    for chunk in &opened.result.as_ref().unwrap().index().chunks {
        cuts.push((toc.data_offset + chunk.offset) as usize);
    }
    cuts
}

#[test]
fn truncated_at_every_boundary_is_a_header_error() {
    let bytes = rich_client();
    for cut in boundaries(&bytes) {
        let err = open_err(&bytes[..cut]);
        assert!(
            matches!(
                &err,
                PackReadError::Header {
                    source: HeaderReadError::TooShort { .. }
                        | HeaderReadError::LengthMismatch { .. },
                    ..
                }
            ),
            "cut at {cut}: {err:?}"
        );
    }
}

/// truncated, with the header's `body_len` fixed to match, so the reader gets
/// past the header and has to catch it in the table of contents
#[test]
fn truncated_with_a_matching_header_is_rejected() {
    let bytes = rich_client();
    for cut in boundaries(&bytes) {
        if cut < 24 {
            continue;
        }
        let mut short = bytes[..cut].to_vec();
        short[16..24].copy_from_slice(&(cut as u64 - 24).to_le_bytes());
        let err = open_err(&short);
        assert!(
            matches!(
                &err,
                PackReadError::TocTruncated { .. } | PackReadError::SectionsDontFillFile { .. }
            ),
            "cut at {cut}: {err:?}"
        );
    }
}

#[test]
fn a_header_len_that_leaves_no_room_for_the_toc_is_rejected() {
    let mut bytes = CommonHeader::new(MagicValue::TBPK, 1, 10)
        .to_bytes()
        .to_vec();
    bytes.extend_from_slice(&[0; 10]);
    let err = open_err(&bytes);
    assert!(
        matches!(
            err,
            PackReadError::TocTruncated {
                file_len: 34,
                toc_end: 88
            }
        ),
        "{err:?}"
    );
}

#[test]
fn oversized_manifest_or_signature_is_rejected() {
    let bytes = rich_client();
    let err = open_err(&with_toc(&bytes, |t| t.manifest_len = MAX_MANIFEST_LEN + 1));
    assert!(
        matches!(err, PackReadError::ManifestTooLarge { len } if len == MAX_MANIFEST_LEN + 1),
        "{err:?}"
    );
    let err = open_err(&with_toc(&bytes, |t| {
        t.signature_len = MAX_SIGNATURE_LEN + 1;
    }));
    assert!(
        matches!(err, PackReadError::SignatureTooLarge { len } if len == MAX_SIGNATURE_LEN + 1),
        "{err:?}"
    );
}

#[test]
fn toc_with_a_gap_or_overlap_is_rejected() {
    let bytes = rich_client();
    let edits: [(&str, fn(&mut TableOfContents)); 5] = [
        ("gap before manifest", |t| t.manifest_offset += 1),
        ("overlap into the toc", |t| t.manifest_offset -= 1),
        ("gap before signature", |t| t.signature_offset += 1),
        ("index overlaps manifest", |t| t.index_offset -= 1),
        ("gap before data", |t| t.data_offset += 1),
    ];
    for (what, edit) in edits {
        let err = open_err(&with_toc(&bytes, edit));
        assert!(
            matches!(err, PackReadError::SectionOutOfPlace { .. }),
            "{what}: {err:?}"
        );
    }
}

#[test]
fn toc_that_overflows_is_rejected() {
    let bytes = rich_client();
    let err = open_err(&with_toc(&bytes, |t| t.index_len = u64::MAX));
    assert!(
        matches!(
            err,
            PackReadError::SectionOverflow {
                section: "index",
                ..
            }
        ),
        "{err:?}"
    );
    let err = open_err(&with_toc(&bytes, |t| t.data_len = u64::MAX - 10));
    assert!(
        matches!(
            err,
            PackReadError::SectionOverflow {
                section: "data",
                ..
            }
        ),
        "{err:?}"
    );
}

#[test]
fn toc_that_ends_before_the_file_is_rejected() {
    let bytes = rich_client();
    let err = open_err(&with_toc(&bytes, |t| t.data_len -= 1));
    assert!(
        matches!(err, PackReadError::SectionsDontFillFile { .. }),
        "{err:?}"
    );
}

// signature

#[test]
fn unsigned_pack_is_rejected_without_allow_unsigned() {
    let err = open_with(&rich_client(), Target::Client, false)
        .result
        .err();
    assert!(
        matches!(err, Some(PackReadError::UnsignedNotAllowed)),
        "{err:?}"
    );
}

// manifest

#[test]
fn wrong_target_is_rejected() {
    let err = open_with(&rich_client(), Target::Server, true).result.err();
    assert!(
        matches!(
            err,
            Some(PackReadError::WrongTarget {
                expected: Target::Server,
                found: Target::Client
            })
        ),
        "{err:?}"
    );
}

/// replaces the manifest section with `manifest`
fn with_manifest_raw(manifest: &[u8]) -> Vec<u8> {
    let bytes = rich_client();
    let parts = Parts::of(&bytes);
    let index = postcard::to_allocvec(&parts.index).unwrap();
    lay_out(manifest, &parts.signature, &index, &parts.data)
}

fn manifest_raw() -> Vec<u8> {
    let mut parts = Parts::of(&rich_client());
    let index = postcard::to_allocvec(&parts.index).unwrap();
    parts.manifest.index = IndexRef {
        len: index.len() as u64,
        hash: blake3::derive_key(INDEX, &index),
    };
    TbManifest::encode(parts.manifest).unwrap().raw
}

#[test]
fn manifest_with_a_bad_header_is_rejected() {
    let mut raw = manifest_raw();
    raw[0..4].copy_from_slice(b"TBSG");
    let err = open_err(&with_manifest_raw(&raw));
    assert!(
        matches!(
            &err,
            PackReadError::SectionHeader {
                section: "manifest",
                source: HeaderReadError::WrongMagic { .. }
            }
        ),
        "{err:?}"
    );

    let err = open_err(&with_manifest_raw(&[0; 10]));
    assert!(
        matches!(
            &err,
            PackReadError::SectionHeader {
                section: "manifest",
                source: HeaderReadError::TooShort { file_len: 10 }
            }
        ),
        "{err:?}"
    );
}

#[test]
fn manifest_with_trailing_bytes_is_rejected() {
    let mut raw = manifest_raw();
    raw.push(0);
    let body_len = raw.len() as u64 - 24;
    raw[16..24].copy_from_slice(&body_len.to_le_bytes());
    let err = open_err(&with_manifest_raw(&raw));
    assert!(
        matches!(
            err,
            PackReadError::TrailingBytes {
                section: "manifest",
                len: 1
            }
        ),
        "{err:?}"
    );
}

#[test]
fn manifest_that_doesnt_decode_is_rejected() {
    let mut raw = CommonHeader::new(MagicValue::TBMN, 1, 4)
        .to_bytes()
        .to_vec();
    raw.extend_from_slice(&[0xff; 4]);
    let err = open_err(&with_manifest_raw(&raw));
    assert!(
        matches!(
            err,
            PackReadError::DecodeSection {
                section: "manifest",
                ..
            }
        ),
        "{err:?}"
    );
}

fn file_index(parts: &Parts, path: &str) -> usize {
    parts
        .manifest
        .files
        .iter()
        .position(|f| f.path == path)
        .unwrap()
}

#[test]
fn invalid_paths_are_rejected() {
    for bad in ["Big/noise.bin", "../x", "a//b", "con.txt", ""] {
        let err = open_err(&edited(|p| p.manifest.files[0].path = bad.into()));
        assert!(
            matches!(&err, PackReadError::InvalidFilePath { file: 0, path, .. } if path == bad),
            "{bad}: {err:?}"
        );
    }
}

#[test]
fn unsorted_or_duplicate_files_are_rejected() {
    let err = open_err(&edited(|p| p.manifest.files.swap(0, 1)));
    assert!(
        matches!(err, PackReadError::FilesNotSorted { file: 1, .. }),
        "{err:?}"
    );
    let err = open_err(&edited(|p| {
        p.manifest.files[1].path = p.manifest.files[0].path.clone();
    }));
    assert!(
        matches!(err, PackReadError::FilesNotSorted { file: 1, .. }),
        "{err:?}"
    );
}

#[test]
fn out_of_range_file_index_is_rejected() {
    let err = open_err(&edited(|p| p.manifest.assets[0].file = 99));
    assert!(
        matches!(
            err,
            PackReadError::FileIndexOutOfRange {
                table: "assets",
                file: 99,
                ..
            }
        ),
        "{err:?}"
    );
    let err = open_err(&edited(|p| p.manifest.modules[0].file = u32::MAX));
    assert!(
        matches!(
            err,
            PackReadError::FileIndexOutOfRange {
                table: "modules",
                ..
            }
        ),
        "{err:?}"
    );
}

#[test]
fn duplicate_ids_are_rejected() {
    let err = open_err(&edited(|p| {
        p.manifest.assets[1].id = p.manifest.assets[0].id.clone();
    }));
    assert!(
        matches!(
            err,
            PackReadError::DuplicateId {
                table: "assets",
                ..
            }
        ),
        "{err:?}"
    );
    let err = open_err(&edited(|p| {
        let module = p.manifest.modules[0].clone();
        p.manifest.modules.push(module);
    }));
    assert!(
        matches!(
            err,
            PackReadError::DuplicateId {
                table: "modules",
                ..
            }
        ),
        "{err:?}"
    );
}

#[test]
fn asset_and_module_may_share_an_id() {
    // separate tables, so not a duplicate
    let bytes = edited(|p| {
        let id = p.manifest.modules[0].id.clone();
        p.manifest.assets[0].id = id;
    });
    assert!(open(&bytes).result.is_ok());
}

#[test]
fn module_that_isnt_wasm_is_rejected() {
    let err = open_err(&edited(|p| {
        p.manifest.modules[0].file = file_index(p, "tiny/a.txt") as u32;
    }));
    assert!(
        matches!(&err, PackReadError::ModuleNotWasm { path, .. } if path == "tiny/a.txt"),
        "{err:?}"
    );
}

// index

#[test]
fn index_len_mismatch_is_rejected() {
    let bytes = rich_client();
    let parts = Parts::of(&bytes);
    let index = postcard::to_allocvec(&parts.index).unwrap();
    let mut manifest = parts.manifest;
    manifest.index = IndexRef {
        len: index.len() as u64 + 1,
        hash: blake3::derive_key(INDEX, &index),
    };
    let manifest = TbManifest::encode(manifest).unwrap().raw;
    let err = open_err(&lay_out(&manifest, &parts.signature, &index, &parts.data));
    assert!(
        matches!(err, PackReadError::IndexLenMismatch { .. }),
        "{err:?}"
    );
}

#[test]
fn index_hash_mismatch_is_rejected() {
    let mut bytes = rich_client();
    let toc = toc_of(&bytes);
    // the last index byte is part of the last file location, decoding would
    // still succeed, so only the hash catches it
    bytes[(toc.index_offset + toc.index_len - 1) as usize] ^= 0x01;
    let err = open_err(&bytes);
    assert!(
        matches!(err, PackReadError::IndexHashMismatch { .. }),
        "{err:?}"
    );
}

#[test]
fn index_with_trailing_bytes_or_garbage_is_rejected() {
    let parts = Parts::of(&rich_client());
    let mut index = postcard::to_allocvec(&parts.index).unwrap();
    index.push(0);
    let err = open_err(&parts.assemble_with_index(&index));
    assert!(
        matches!(
            err,
            PackReadError::TrailingBytes {
                section: "index",
                len: 1
            }
        ),
        "{err:?}"
    );

    let parts = Parts::of(&rich_client());
    let err = open_err(&parts.assemble_with_index(&[0xff; 8]));
    assert!(
        matches!(
            err,
            PackReadError::DecodeSection {
                section: "index",
                ..
            }
        ),
        "{err:?}"
    );
}

#[test]
fn bad_chunk_size_is_rejected() {
    for chunk_size in [
        0,
        3,
        MIN_CHUNK_SIZE / 2,
        MIN_CHUNK_SIZE + 1,
        MAX_CHUNK_SIZE * 2,
    ] {
        let err = open_err(&edited(|p| p.index.chunk_size = chunk_size));
        assert!(
            matches!(err, PackReadError::InvalidChunkSize { chunk_size: c } if c == chunk_size),
            "{chunk_size}: {err:?}"
        );
    }
}

#[test]
fn chunks_out_of_order_or_overlapping_are_rejected() {
    let edits: [(&str, fn(&mut Parts)); 3] = [
        ("same offset", |p| {
            p.index.chunks[1].offset = p.index.chunks[0].offset;
        }),
        ("overlap", |p| p.index.chunks[1].offset -= 1),
        ("descending", |p| p.index.chunks.swap(0, 1)),
    ];
    for (what, edit) in edits {
        let err = open_err(&edited(edit));
        assert!(
            matches!(err, PackReadError::ChunkOutOfOrder { chunk: 1, .. }),
            "{what}: {err:?}"
        );
    }
}

#[test]
fn chunk_past_the_data_section_is_rejected() {
    let edits: [(&str, fn(&mut Parts)); 2] = [
        ("one byte past", |p| {
            let last = p.index.chunks.len() - 1;
            p.index.chunks[last].offset += 1;
        }),
        ("offset overflows", |p| {
            let last = p.index.chunks.len() - 1;
            p.index.chunks[last].offset = u64::MAX;
        }),
    ];
    for (what, edit) in edits {
        let err = open_err(&edited(edit));
        assert!(
            matches!(err, PackReadError::ChunkPastData { .. }),
            "{what}: {err:?}"
        );
    }
}

fn first_chunk_with(parts: &Parts, compression: Compression) -> usize {
    parts
        .index
        .chunks
        .iter()
        .position(|c| c.compression == compression)
        .unwrap()
}

#[test]
fn bad_raw_len_is_rejected() {
    for raw_len in [0, MIN_CHUNK_SIZE + 1] {
        let err = open_err(&edited(|p| {
            let chunk = first_chunk_with(p, Compression::Zstd);
            p.index.chunks[chunk].raw_len = raw_len;
        }));
        assert!(
            matches!(err, PackReadError::ChunkRawLen { raw_len: r, .. } if r == raw_len),
            "{raw_len}: {err:?}"
        );
    }
}

#[test]
fn uncompressed_chunk_with_mismatched_lens_is_rejected() {
    let err = open_err(&edited(|p| {
        let chunk = first_chunk_with(p, Compression::None);
        p.index.chunks[chunk].raw_len -= 1;
    }));
    assert!(
        matches!(err, PackReadError::UncompressedLenMismatch { .. }),
        "{err:?}"
    );
}

#[test]
fn compressed_chunk_that_isnt_smaller_is_rejected() {
    let err = open_err(&edited(|p| {
        let chunk = first_chunk_with(p, Compression::Zstd);
        p.index.chunks[chunk].raw_len = p.index.chunks[chunk].stored_len;
    }));
    assert!(
        matches!(err, PackReadError::CompressedNotSmaller { .. }),
        "{err:?}"
    );
}

#[test]
fn file_count_mismatch_is_rejected() {
    let err = open_err(&edited(|p| {
        p.index.files.pop();
    }));
    assert!(
        matches!(err, PackReadError::FileCountMismatch { .. }),
        "{err:?}"
    );
}

#[test]
fn file_past_the_last_chunk_is_rejected() {
    let edits: [(&str, fn(&mut Parts)); 3] = [
        ("first_chunk out of range", |p| {
            let file = file_index(p, "tiny/a.txt");
            p.index.files[file].first_chunk = p.index.chunks.len() as u32;
        }),
        ("size too big", |p| {
            let file = file_index(p, "tiny/a.txt");
            p.manifest.files[file].size = 1 << 40;
        }),
        ("size overflows", |p| {
            let file = file_index(p, "tiny/a.txt");
            p.manifest.files[file].size = u64::MAX;
        }),
    ];
    for (what, edit) in edits {
        let err = open_err(&edited(edit));
        assert!(
            matches!(err, PackReadError::FilePastChunks { .. }),
            "{what}: {err:?}"
        );
    }
}

#[test]
fn empty_file_with_a_location_is_rejected() {
    let err = open_err(&edited(|p| {
        let file = file_index(p, "tiny/empty.txt");
        p.index.files[file].first_chunk = 1;
    }));
    assert!(
        matches!(err, PackReadError::EmptyFileLocation { first_chunk: 1, .. }),
        "{err:?}"
    );
}

#[test]
fn file_starting_past_its_chunk_is_rejected() {
    let err = open_err(&edited(|p| {
        let file = file_index(p, "tiny/a.txt");
        let chunk = p.index.files[file].first_chunk as usize;
        p.index.files[file].offset_in_chunk = p.index.chunks[chunk].raw_len;
    }));
    assert!(
        matches!(err, PackReadError::FileStartOutsideChunk { .. }),
        "{err:?}"
    );
}

// corruption

/// opens `bytes` and, if that works, reads every file. corruption must only
/// ever produce errors: a panic fails the test
fn open_and_read_all(bytes: &[u8]) {
    let opened = open(bytes);
    if let Ok(archive) = &opened.result {
        for entry in &archive.manifest().files {
            let _ = archive.read_file(&entry.path);
        }
        let _ = archive.read_range(0, 0, u64::MAX);
    }
}

/// flips every bit pattern 0xff into each byte of the header, table of
/// contents, manifest and index, one at a time
#[test]
fn every_metadata_byte_flipped_is_handled() {
    let bytes = rich_client();
    let toc = toc_of(&bytes);
    for at in 0..toc.data_offset as usize {
        let mut bad = bytes.clone();
        bad[at] ^= 0xff;
        open_and_read_all(&bad);
    }
}

#[test]
fn random_corruption_is_handled() {
    let bytes = rich_client();
    let toc = toc_of(&bytes);
    let mut rng = Rng(0x00c0_ffee);
    for _ in 0..300 {
        let mut bad = bytes.clone();
        for _ in 0..=rng.below(4) {
            // mostly metadata, which has the most checks to get past
            let at = if rng.below(4) == 0 {
                rng.below(bad.len())
            } else {
                rng.below(toc.data_offset as usize)
            };
            bad[at] = rng.next() as u8;
        }
        if rng.below(8) == 0 {
            let cut = rng.below(bad.len());
            bad.truncate(cut);
        }
        open_and_read_all(&bad);
    }
}

#[test]
fn random_garbage_is_handled() {
    let mut rng = Rng(7);
    for _ in 0..200 {
        let len = rng.below(512);
        let mut bad = rng.bytes(len);
        // give some of them a valid header so the toc is reached
        if len >= 24 && rng.below(2) == 0 {
            bad[..24].copy_from_slice(
                &CommonHeader::new(MagicValue::TBPK, 1, len as u64 - 24).to_bytes(),
            );
        }
        open_and_read_all(&bad);
    }
}

// signature verification

/// the common header's `reserved` field. HEADER.md says it must be 0, but
/// its reading rules don't check it, and neither the pack's own header nor the
/// signature section's header is covered by the signature, so flipping these
/// bytes is the one change a signed pack doesn't notice
const RESERVED: std::ops::Range<usize> = 12..16;

/// the rich pack, signed by `signer`. built once per call
fn signed_client() -> Vec<u8> {
    let dir = rich_dir();
    build(
        &dir.0.join("manifest.toml"),
        Target::Client,
        MIN_CHUNK_SIZE,
        true,
    )
}

/// a pack's four sections exactly as stored: manifest, signature, index, data
fn raw_sections(bytes: &[u8]) -> [Vec<u8>; 4] {
    let toc = toc_of(bytes);
    let section = |offset: u64, len: u64| bytes[offset as usize..(offset + len) as usize].to_vec();
    [
        section(toc.manifest_offset, toc.manifest_len),
        section(toc.signature_offset, toc.signature_len),
        section(toc.index_offset, toc.index_len),
        section(toc.data_offset, toc.data_len),
    ]
}

/// `bytes` with its signature section replaced by `signature`
fn with_signature_raw(bytes: &[u8], signature: &[u8]) -> Vec<u8> {
    let [manifest, _, index, data] = raw_sections(bytes);
    lay_out(&manifest, signature, &index, &data)
}

/// `bytes` with its manifest section replaced by `manifest`, keeping the
/// signature
fn with_signed_manifest_raw(bytes: &[u8], manifest: &[u8]) -> Vec<u8> {
    let [_, signature, index, data] = raw_sections(bytes);
    lay_out(manifest, &signature, &index, &data)
}

/// the decoded signature of a signed pack
fn signature_of(bytes: &[u8]) -> SignatureV1 {
    let [_, signature, ..] = raw_sections(bytes);
    postcard::from_bytes(&signature[HEADER_LEN as usize..]).unwrap()
}

/// a whole signature section for `body`
fn signature_section(body: SignatureV1) -> Vec<u8> {
    TbSignature::new(body).unwrap().to_bytes().unwrap()
}

/// `bytes` re-signed over `message` by `key` under `cert`
fn resigned(bytes: &[u8], key: &SigningKey, cert: Certificate, message: &[u8]) -> Vec<u8> {
    let signature = key.sign(&pack_digest(message)).to_bytes();
    with_signature_raw(bytes, &signature_section(SignatureV1::new(cert, signature)))
}

/// `bytes` re-signed over its own manifest by `key` under `cert`
fn signed_with(bytes: &[u8], key: &SigningKey, cert: Certificate) -> Vec<u8> {
    let [manifest, ..] = raw_sections(bytes);
    resigned(bytes, key, cert, &manifest)
}

/// `bytes` with its certificate replaced, keeping the pack signature
fn with_cert(bytes: &[u8], cert: Certificate) -> Vec<u8> {
    let signature = signature_of(bytes);
    with_signature_raw(
        bytes,
        &signature_section(SignatureV1::new(cert, *signature.signature())),
    )
}

/// the error opening `bytes` with `config`, panics if it opens
fn open_err_with(bytes: &[u8], config: &RuntimePackConfig) -> PackReadError {
    let file = Temp::new("signed.tbpk");
    std::fs::write(&file.0, bytes).unwrap();
    match TbpkArchive::open(&file.0, Target::Client, config) {
        Ok(archive) => panic!("expected an error, opened {archive:?}"),
        Err(e) => e,
    }
}

/// the error opening `bytes` the way `--dev` does: dev root trusted, unsigned
/// packs refused so nothing can slip through unsigned
fn signed_err(bytes: &[u8]) -> PackReadError {
    open_err_with(bytes, &config(false))
}

/// opens with the dev root trusted and unsigned packs refused
fn opens_signed(bytes: &[u8]) -> bool {
    let file = Temp::new("signed_ok.tbpk");
    std::fs::write(&file.0, bytes).unwrap();
    TbpkArchive::open(&file.0, Target::Client, &config(false)).is_ok()
}

#[test]
fn rebuilt_signed_pack_still_opens() {
    let bytes = signed_client();
    // the helpers rebuild packs the same way the writer lays them out
    let [manifest, signature, index, data] = raw_sections(&bytes);
    assert_eq!(lay_out(&manifest, &signature, &index, &data), bytes);
    assert!(opens_signed(&signed_with(
        &bytes,
        &signing_key(),
        signature_of(&bytes).cert().clone()
    )));
}

#[test]
fn every_flipped_manifest_byte_fails_the_signature() {
    let bytes = signed_client();
    let [manifest, ..] = raw_sections(&bytes);
    // every byte, header included: the signature is checked before the
    // manifest's header or body is looked at
    for at in 0..manifest.len() {
        let mut bad = manifest.clone();
        bad[at] ^= 0x01;
        let err = signed_err(&with_signed_manifest_raw(&bytes, &bad));
        assert!(
            matches!(err, PackReadError::PackSignatureInvalid { .. }),
            "byte {at}: {err:?}"
        );
    }
}

#[test]
fn manifest_signed_then_extended_fails_the_signature() {
    let bytes = signed_client();
    let [mut manifest, ..] = raw_sections(&bytes);
    manifest.push(0);
    let err = signed_err(&with_signed_manifest_raw(&bytes, &manifest));
    assert!(
        matches!(err, PackReadError::PackSignatureInvalid { .. }),
        "{err:?}"
    );
}

#[test]
fn every_flipped_signature_byte_is_rejected() {
    let bytes = signed_client();
    let original = signature_of(&bytes);
    for at in 0..64 {
        let mut signature = *original.signature();
        signature[at] ^= 0x01;
        let bad = with_signature_raw(
            &bytes,
            &signature_section(SignatureV1::new(original.cert().clone(), signature)),
        );
        let err = signed_err(&bad);
        assert!(
            matches!(err, PackReadError::PackSignatureInvalid { .. }),
            "byte {at}: {err:?}"
        );
    }
}

#[test]
fn every_flipped_signature_section_byte_is_rejected() {
    // raw flips anywhere in the section: header, lengths, certificate and
    // signature. each must be refused, by whichever check sees it first
    let bytes = signed_client();
    let [_, signature, ..] = raw_sections(&bytes);
    for at in (0..signature.len()).filter(|at| !RESERVED.contains(at)) {
        let mut bad = signature.clone();
        bad[at] ^= 0x01;
        assert!(
            !opens_signed(&with_signature_raw(&bytes, &bad)),
            "flipping byte {at} of the signature section still opened"
        );
    }
}

#[test]
fn every_flipped_certificate_key_or_root_signature_byte_is_rejected() {
    let bytes = signed_client();
    let cert = signature_of(&bytes).cert().clone();
    for at in 0..32 {
        let mut public_key = *cert.public_key();
        public_key[at] ^= 0x01;
        let bad = with_cert(
            &bytes,
            Certificate::new(
                cert.purpose(),
                public_key,
                *cert.root_key_id(),
                *cert.root_signature(),
            ),
        );
        let err = signed_err(&bad);
        assert!(
            matches!(err, PackReadError::CertificateSignatureInvalid { .. }),
            "public key byte {at}: {err:?}"
        );
    }
    for at in 0..64 {
        let mut root_signature = *cert.root_signature();
        root_signature[at] ^= 0x01;
        let bad = with_cert(
            &bytes,
            Certificate::new(
                cert.purpose(),
                *cert.public_key(),
                *cert.root_key_id(),
                root_signature,
            ),
        );
        let err = signed_err(&bad);
        assert!(
            matches!(err, PackReadError::CertificateSignatureInvalid { .. }),
            "root signature byte {at}: {err:?}"
        );
    }
}

#[test]
fn flipped_certificate_purpose_is_rejected() {
    let bytes = signed_client();
    let cert = signature_of(&bytes).cert().clone();
    // the root signed the purpose, so changing it breaks the certificate
    let bad = with_cert(
        &bytes,
        Certificate::new(
            Purpose::License,
            *cert.public_key(),
            *cert.root_key_id(),
            *cert.root_signature(),
        ),
    );
    let err = signed_err(&bad);
    assert!(
        matches!(err, PackReadError::CertificateSignatureInvalid { .. }),
        "{err:?}"
    );
}

#[test]
fn every_flipped_root_key_id_byte_is_an_unknown_root() {
    let bytes = signed_client();
    let cert = signature_of(&bytes).cert().clone();
    for at in 0..8 {
        let mut root_key_id = *cert.root_key_id();
        root_key_id[at] ^= 0x01;
        let bad = with_cert(
            &bytes,
            Certificate::new(
                cert.purpose(),
                *cert.public_key(),
                root_key_id,
                *cert.root_signature(),
            ),
        );
        let err = signed_err(&bad);
        assert!(
            matches!(err, PackReadError::UnknownRoot { trusted, .. } if trusted == ROOT_PUBLIC_KEYS.len() + 1),
            "byte {at}: {err:?}"
        );
    }
}

#[test]
fn certificate_from_an_untrusted_root_is_an_unknown_root() {
    let bytes = signed_client();
    let other_root = SigningKey::from_bytes(&[42; 32]);
    let key = signing_key();
    let cert = certify(&other_root, Purpose::Pack, key.verifying_key().to_bytes());
    let err = signed_err(&signed_with(&bytes, &key, cert));
    assert!(matches!(err, PackReadError::UnknownRoot { .. }), "{err:?}");
}

#[test]
fn certificate_signed_by_a_different_root_is_rejected() {
    // claims the dev root's id, but another root signed it
    let bytes = signed_client();
    let other_root = SigningKey::from_bytes(&[42; 32]);
    let key = signing_key();
    let forged = certify(&other_root, Purpose::Pack, key.verifying_key().to_bytes());
    let cert = Certificate::new(
        Purpose::Pack,
        *forged.public_key(),
        key_id(&DEV_ROOT_PUBLIC_KEY),
        *forged.root_signature(),
    );
    let err = signed_err(&signed_with(&bytes, &key, cert));
    assert!(
        matches!(err, PackReadError::CertificateSignatureInvalid { .. }),
        "{err:?}"
    );
}

#[test]
fn license_certificate_cant_sign_a_pack() {
    let bytes = signed_client();
    let key = signing_key();
    let cert = certify(
        &dev_root(),
        Purpose::License,
        key.verifying_key().to_bytes(),
    );
    let err = signed_err(&signed_with(&bytes, &key, cert));
    assert!(
        matches!(
            err,
            PackReadError::WrongCertificatePurpose {
                expected: Purpose::Pack,
                found: Purpose::License
            }
        ),
        "{err:?}"
    );
}

#[test]
fn certified_key_that_didnt_sign_is_rejected() {
    // a real certificate, but the signature is by another key
    let bytes = signed_client();
    let cert = signature_of(&bytes).cert().clone();
    let err = signed_err(&signed_with(
        &bytes,
        &SigningKey::from_bytes(&[8; 32]),
        cert,
    ));
    assert!(
        matches!(err, PackReadError::PackSignatureInvalid { .. }),
        "{err:?}"
    );
}

#[test]
fn revoked_signing_key_is_rejected() {
    let bytes = signed_client();
    let mut config = config(false);
    config.set_revoked_keys(RevokedKeys::from_iter([signing_key()
        .verifying_key()
        .to_bytes()]));
    let err = open_err_with(&bytes, &config);
    assert!(
        matches!(err, PackReadError::RevokedSigningKey { .. }),
        "{err:?}"
    );
}

#[test]
fn revoked_root_is_rejected() {
    let bytes = signed_client();
    let mut config = config(false);
    config.set_revoked_keys(RevokedKeys::from_iter([DEV_ROOT_PUBLIC_KEY]));
    let err = open_err_with(&bytes, &config);
    assert!(matches!(err, PackReadError::RevokedRoot { .. }), "{err:?}");
}

#[test]
fn revoking_another_key_changes_nothing() {
    let bytes = signed_client();
    let mut config = config(false);
    config.set_revoked_keys(RevokedKeys::from_iter([[1; 32]]));
    let file = Temp::new("revoked_other.tbpk");
    std::fs::write(&file.0, &bytes).unwrap();
    assert!(TbpkArchive::open(&file.0, Target::Client, &config).is_ok());
}

#[test]
fn weak_signing_key_is_rejected() {
    // the identity point, small order: any "signature" could verify under it
    let mut weak = [0u8; 32];
    weak[0] = 1;
    let bytes = signed_client();
    let cert = certify(&dev_root(), Purpose::Pack, weak);
    let err = signed_err(&with_cert(&bytes, cert));
    assert!(
        matches!(err, PackReadError::WeakSigningKey { .. }),
        "{err:?}"
    );
}

#[test]
fn signing_key_that_isnt_a_curve_point_is_rejected() {
    let invalid = (0u8..=255)
        .map(|b| [b; 32])
        .find(|key| ed25519_dalek::VerifyingKey::from_bytes(key).is_err())
        .unwrap();
    let bytes = signed_client();
    let cert = certify(&dev_root(), Purpose::Pack, invalid);
    let err = signed_err(&with_cert(&bytes, cert));
    assert!(
        matches!(err, PackReadError::InvalidSigningKey { .. }),
        "{err:?}"
    );
}

#[test]
fn signature_over_a_re_encoded_manifest_is_rejected() {
    let bytes = signed_client();
    let [manifest_raw, ..] = raw_sections(&bytes);
    let manifest: ManifestV1 = postcard::from_bytes(&manifest_raw[HEADER_LEN as usize..]).unwrap();
    let key = signing_key();
    let cert = signature_of(&bytes).cert().clone();

    // the decoded manifest encoded again without its header: a verifier that
    // re-encoded what it parsed, or skipped the header, would accept this
    let body = postcard::to_allocvec(&manifest).unwrap();
    let err = signed_err(&resigned(&bytes, &key, cert.clone(), &body));
    assert!(
        matches!(err, PackReadError::PackSignatureInvalid { .. }),
        "{err:?}"
    );

    // the same manifest with a newer header version claimed: signed bytes
    // differ from stored bytes, even though both decode the same body
    let mut other_header = manifest_raw;
    other_header[4] ^= 0x02;
    let err = signed_err(&resigned(&bytes, &key, cert, &other_header));
    assert!(
        matches!(err, PackReadError::PackSignatureInvalid { .. }),
        "{err:?}"
    );
}

#[test]
fn signature_section_with_a_bad_header_is_rejected() {
    let bytes = signed_client();
    let [_, signature, ..] = raw_sections(&bytes);

    let mut wrong_magic = signature.clone();
    wrong_magic[0..4].copy_from_slice(b"TBMN");
    let err = signed_err(&with_signature_raw(&bytes, &wrong_magic));
    assert!(
        matches!(
            &err,
            PackReadError::SectionHeader {
                section: "signature",
                source: HeaderReadError::WrongMagic { .. }
            }
        ),
        "{err:?}"
    );

    let mut too_new = signature;
    too_new[4..6].copy_from_slice(&u16::MAX.to_le_bytes());
    let err = signed_err(&with_signature_raw(&bytes, &too_new));
    assert!(
        matches!(
            &err,
            PackReadError::SectionHeader {
                section: "signature",
                source: HeaderReadError::VersionTooNew { .. }
            }
        ),
        "{err:?}"
    );

    let err = signed_err(&with_signature_raw(&bytes, &[0; 10]));
    assert!(
        matches!(
            &err,
            PackReadError::SectionHeader {
                section: "signature",
                source: HeaderReadError::TooShort { file_len: 10 }
            }
        ),
        "{err:?}"
    );
}

#[test]
fn signature_section_with_trailing_bytes_is_rejected() {
    let bytes = signed_client();
    let [_, mut signature, ..] = raw_sections(&bytes);
    signature.push(0);
    let body_len = signature.len() as u64 - u64::from(HEADER_LEN);
    signature[16..24].copy_from_slice(&body_len.to_le_bytes());
    let err = signed_err(&with_signature_raw(&bytes, &signature));
    assert!(
        matches!(
            err,
            PackReadError::TrailingBytes {
                section: "signature",
                len: 1
            }
        ),
        "{err:?}"
    );
}

#[test]
fn signature_section_that_doesnt_decode_is_rejected() {
    let bytes = signed_client();
    let mut garbage = CommonHeader::new(MagicValue::TBSG, 1, 4)
        .to_bytes()
        .to_vec();
    garbage.extend_from_slice(&[0xff; 4]);
    let err = signed_err(&with_signature_raw(&bytes, &garbage));
    assert!(
        matches!(
            err,
            PackReadError::DecodeSection {
                section: "signature",
                ..
            }
        ),
        "{err:?}"
    );
}

#[test]
fn random_signature_sections_never_open() {
    let bytes = signed_client();
    let mut rng = Rng(0x516);
    for _ in 0..200 {
        let len = rng.below(400);
        let mut garbage = rng.bytes(len);
        // most get a valid header, so the body decoder and checks are reached
        if len >= 24 && rng.below(4) != 0 {
            garbage[..24].copy_from_slice(
                &CommonHeader::new(MagicValue::TBSG, 1, len as u64 - 24).to_bytes(),
            );
        }
        assert!(!opens_signed(&with_signature_raw(&bytes, &garbage)));
    }
}

#[test]
fn signed_pack_is_verified_even_with_allow_unsigned() {
    let bytes = signed_client();
    let [mut manifest, ..] = raw_sections(&bytes);
    let last = manifest.len() - 1;
    manifest[last] ^= 0x01;
    let err = open_err_with(&with_signed_manifest_raw(&bytes, &manifest), &config(true));
    assert!(
        matches!(err, PackReadError::PackSignatureInvalid { .. }),
        "{err:?}"
    );
}

/// the default config trusts only `ROOT_PUBLIC_KEYS`, which never holds the
/// dev root. so a dev root signed pack is refused by every build's defaults,
/// and by every config of a build without the `dev` feature
#[test]
fn default_config_doesnt_trust_the_dev_root() {
    let bytes = build(&basic1(), Target::Client, DEFAULT_CHUNK_SIZE, true);
    let err = open_err_with(&bytes, &RuntimePackConfig::default());
    if ROOT_PUBLIC_KEYS.is_empty() {
        assert!(
            matches!(err, PackReadError::NoTrustedRoots { .. }),
            "{err:?}"
        );
        let message = err.to_string();
        assert!(message.contains("ROOT_PUBLIC_KEYS` is empty"), "{message}");
    } else {
        assert!(matches!(err, PackReadError::UnknownRoot { .. }), "{err:?}");
    }
}

#[test]
fn unsigned_pack_is_rejected_by_the_default_config() {
    let file = Temp::new("unsigned_default.tbpk");
    std::fs::write(&file.0, rich_client()).unwrap();
    let err = TbpkArchive::open(&file.0, Target::Client, &RuntimePackConfig::default()).err();
    assert!(
        matches!(err, Some(PackReadError::UnsignedNotAllowed)),
        "{err:?}"
    );
}

#[test]
fn errors_never_name_key_material() {
    let bytes = signed_client();
    let key = signing_key();
    let public = key.verifying_key().to_bytes();
    let errors = [
        signed_err(&signed_with(
            &bytes,
            &SigningKey::from_bytes(&[8; 32]),
            signature_of(&bytes).cert().clone(),
        )),
        signed_err(&signed_with(
            &bytes,
            &key,
            certify(&dev_root(), Purpose::License, public),
        )),
        open_err_with(&bytes, &RuntimePackConfig::default()),
    ];
    let hex = |bytes: &[u8]| {
        bytes.iter().fold(String::new(), |mut hex, b| {
            let _ = std::fmt::Write::write_fmt(&mut hex, format_args!("{b:02x}"));
            hex
        })
    };
    for err in errors {
        let message = report(&err);
        for secret in [
            hex(&public),
            hex(&DEV_ROOT_PUBLIC_KEY),
            hex(&DEV_ROOT_SEED),
            hex(&key.to_bytes()),
        ] {
            assert!(!message.contains(&secret), "{message}");
        }
    }
}

// corruption of signed packs

#[test]
fn every_metadata_byte_flipped_in_a_signed_pack_is_handled() {
    let bytes = signed_client();
    let toc = toc_of(&bytes);
    let signature_start = toc.signature_offset as usize;
    let unchecked =
        |at: &usize| RESERVED.contains(at) || RESERVED.contains(&at.wrapping_sub(signature_start));
    for at in (0..toc.data_offset as usize).filter(|at| !unchecked(at)) {
        let mut bad = bytes.clone();
        bad[at] ^= 0xff;
        let file = Temp::new("signed_flip.tbpk");
        std::fs::write(&file.0, &bad).unwrap();
        if let Ok(archive) = TbpkArchive::open(&file.0, Target::Client, &config(false)) {
            // the manifest is signed, the index is covered by the manifest's
            // index hash, and the header and toc layout are fully checked,
            // so no byte but the two headers' `RESERVED` may change and
            // still open
            for entry in &archive.manifest().files {
                let _ = archive.read_file(&entry.path);
            }
            panic!("flipping byte {at} of a signed pack's metadata still opened");
        }
    }
}

#[test]
fn random_corruption_of_a_signed_pack_is_handled() {
    let bytes = signed_client();
    let toc = toc_of(&bytes);
    let mut rng = Rng(0x5167);
    for _ in 0..300 {
        let mut bad = bytes.clone();
        for _ in 0..=rng.below(4) {
            let at = if rng.below(4) == 0 {
                rng.below(bad.len())
            } else {
                rng.below(toc.data_offset as usize)
            };
            bad[at] = rng.next() as u8;
        }
        if rng.below(8) == 0 {
            let cut = rng.below(bad.len());
            bad.truncate(cut);
        }
        let file = Temp::new("signed_random.tbpk");
        std::fs::write(&file.0, &bad).unwrap();
        if let Ok(archive) = TbpkArchive::open(&file.0, Target::Client, &config(false)) {
            for entry in &archive.manifest().files {
                let _ = archive.read_file(&entry.path);
            }
        }
    }
}

// chunk cache

/// an archive with a chunk cache of `cap` bytes. the file lives as long as
/// the returned `Temp`
fn open_cached(bytes: &[u8], cap: u64) -> (Temp, TbpkArchive) {
    let file = Temp::new("cached.tbpk");
    std::fs::write(&file.0, bytes).unwrap();
    let archive =
        TbpkArchive::open_with_cache(&file.0, Target::Client, &config(true), cap).unwrap();
    (file, archive)
}

fn first_chunk_of(archive: &TbpkArchive, path: &str) -> u32 {
    let file = archive
        .manifest()
        .files
        .iter()
        .position(|f| f.path == path)
        .unwrap();
    archive.index().files[file].first_chunk
}

#[test]
fn files_sharing_a_chunk_decompress_it_once() {
    let (_file, archive) = open_cached(&rich_client(), CHUNK_CACHE_BYTES);
    assert_eq!(
        first_chunk_of(&archive, "tiny/a.txt"),
        first_chunk_of(&archive, "tiny/b.txt"),
        "the fixture's tiny files should share a chunk"
    );
    let a = archive.read_file("tiny/a.txt").unwrap();
    assert_eq!(a, b"alpha");
    assert_eq!(archive.chunk_reads(), 1);
    archive.read_file("tiny/b.txt").unwrap();
    archive.read_file("tiny/a.txt").unwrap();
    assert_eq!(archive.chunk_reads(), 1, "the shared chunk was read again");
}

#[test]
fn chunks_a_read_used_whole_arent_cached() {
    let (_file, archive) = open_cached(&rich_client(), CHUNK_CACHE_BYTES);
    // a large file's chunks are its own, a read uses each one whole
    archive.read_file("big/noise.bin").unwrap();
    assert_eq!(archive.cached_bytes(), 0);
}

#[test]
fn cache_never_passes_its_cap() {
    let cap = 100 * 1024;
    let (_file, archive) = open_cached(&rich_client(), cap);
    let paths: Vec<String> = archive
        .manifest()
        .files
        .iter()
        .map(|f| f.path.clone())
        .collect();
    let mut rng = Rng(9);
    for _ in 0..50 {
        let path = &paths[rng.below(paths.len())];
        let size = archive
            .manifest()
            .files
            .iter()
            .find(|f| &f.path == path)
            .unwrap()
            .size;
        let start = rng.below(size as usize + 1) as u64;
        let len = rng.below((size - start) as usize + 1) as u64;
        let file = archive
            .manifest()
            .files
            .iter()
            .position(|f| &f.path == path)
            .unwrap();
        archive.read_range(file, start, len).unwrap();
        assert!(archive.cached_bytes() <= cap, "{}", archive.cached_bytes());
    }
}

#[test]
fn chunk_bigger_than_the_cap_is_never_cached() {
    let (_file, archive) = open_cached(&rich_client(), 1);
    archive.read_file("tiny/a.txt").unwrap();
    archive.read_file("tiny/a.txt").unwrap();
    assert_eq!(archive.cached_bytes(), 0);
    assert_eq!(archive.chunk_reads(), 2);
}

#[test]
fn corrupted_chunk_is_never_cached() {
    let bytes = rich_client();
    let toc = toc_of(&bytes);
    let (_clean, clean) = open_cached(&bytes, CHUNK_CACHE_BYTES);
    let chunk = first_chunk_of(&clean, "tiny/a.txt") as usize;
    let offset = clean.index().chunks[chunk].offset;

    let mut bad = bytes;
    bad[(toc.data_offset + offset) as usize] ^= 0x01;
    let (_file, archive) = open_cached(&bad, CHUNK_CACHE_BYTES);
    for read in 1..=3 {
        let err = archive.read_file("tiny/a.txt").err();
        assert!(
            matches!(err, Some(PackReadError::ChunkHashMismatch { .. })),
            "{err:?}"
        );
        assert_eq!(
            archive.chunk_reads(),
            read,
            "a bad chunk came from the cache"
        );
    }
    assert_eq!(archive.cached_bytes(), 0);
}

// concurrency

#[test]
fn concurrent_reads_of_different_files_are_right() {
    let dir = rich_dir();
    let bytes = build(
        &dir.0.join("manifest.toml"),
        Target::Client,
        MIN_CHUNK_SIZE,
        false,
    );
    // a small cache, so threads also evict each other's chunks
    let (_file, archive) = open_cached(&bytes, 128 * 1024);
    let archive = std::sync::Arc::new(archive);
    let expected: Vec<(String, Vec<u8>)> = archive
        .manifest()
        .files
        .iter()
        .map(|f| (f.path.clone(), std::fs::read(dir.0.join(&f.path)).unwrap()))
        .collect();
    let expected = std::sync::Arc::new(expected);

    let threads: Vec<_> = (0..8u64)
        .map(|seed| {
            let archive = std::sync::Arc::clone(&archive);
            let expected = std::sync::Arc::clone(&expected);
            std::thread::spawn(move || {
                let mut rng = Rng(seed + 1);
                for _ in 0..40 {
                    let (path, want) = &expected[rng.below(expected.len())];
                    let got = archive.read_file(path).unwrap();
                    assert!(&got == want, "`{path}` read back wrong");
                }
            })
        })
        .collect();
    for thread in threads {
        assert!(thread.join().is_ok(), "a reader thread panicked");
    }
}

// fuzz regressions (fuzz/regressions/pack_*)

/// `pack_sections/overlong_varint_index`: postcard reads `f2 ff ff 00` as the
/// same number as `f2 ff 7f`, so one index (or manifest) had many encodings.
/// bodies must now be exactly their canonical encoding
#[test]
fn index_with_an_overlong_varint_is_rejected() {
    let parts = Parts::of(&rich_client());
    let canonical = postcard::to_allocvec(&parts.index).unwrap();
    // chunk_size is the first field: 64 KiB is `80 80 04`, padded to
    // `80 80 84 00` it decodes to the same index
    assert_eq!(&canonical[..3], &[0x80, 0x80, 0x04]);
    let mut overlong = vec![0x80, 0x80, 0x84, 0x00];
    overlong.extend_from_slice(&canonical[3..]);
    let decoded: IndexV1 = postcard::from_bytes(&overlong).unwrap();
    assert_eq!(
        decoded, parts.index,
        "postcard still accepts the overlong form"
    );

    let err = open_err(&parts.assemble_with_index(&overlong));
    assert!(
        matches!(err, PackReadError::NonCanonical { section: "index" }),
        "{err:?}"
    );
}

#[test]
fn manifest_with_an_overlong_varint_is_rejected() {
    let raw = manifest_raw();
    // the body starts with the target's variant index, `00` for Client
    assert_eq!(raw[24], 0x00);
    let mut overlong = raw[..24].to_vec();
    overlong.extend_from_slice(&[0x80, 0x00]);
    overlong.extend_from_slice(&raw[25..]);
    let body_len = overlong.len() as u64 - 24;
    overlong[16..24].copy_from_slice(&body_len.to_le_bytes());
    let err = open_err(&with_manifest_raw(&overlong));
    assert!(
        matches!(
            err,
            PackReadError::NonCanonical {
                section: "manifest"
            }
        ),
        "{err:?}"
    );
}

/// a tiny unsigned pack whose one file claims 1 GiB: 64 zstd chunks of one
/// stored byte each, each claiming `MAX_CHUNK_SIZE` raw bytes. every chunk's
/// hash is right, so the read only fails when the first one won't
/// decompress
fn amplifying_pack() -> Vec<u8> {
    let mut parts = Parts::of(&rich_client());
    parts.data = (0u8..64).collect();
    parts.index = IndexV1 {
        chunk_size: MAX_CHUNK_SIZE,
        chunks: (0u8..64)
            .map(|i| ChunkEntry {
                offset: u64::from(i),
                stored_len: 1,
                raw_len: MAX_CHUNK_SIZE,
                compression: Compression::Zstd,
                hash: blake3::derive_key(CHUNK, &[i]),
            })
            .collect(),
        files: vec![FileLocation {
            first_chunk: 0,
            offset_in_chunk: 0,
        }],
    };
    parts.manifest.files = vec![FileEntry {
        path: "big.bin".into(),
        size: 64 * u64::from(MAX_CHUNK_SIZE),
    }];
    parts.manifest.assets.clear();
    parts.manifest.modules.clear();
    parts.assemble()
}

/// a 2.7 KB pack claiming a 1 GiB file used to make `read_range` reserve
/// the whole 1 GiB before verifying a single chunk. the output now grows only
/// as chunks verify, so the largest allocation is about one chunk
#[test]
fn claimed_file_size_isnt_allocated_before_chunks_verify() {
    let bytes = amplifying_pack();
    assert!(bytes.len() < 4096);
    let opened = open(&bytes);
    let archive = match &opened.result {
        Ok(archive) => archive,
        Err(e) => panic!("{}", report(e)),
    };
    assert_eq!(archive.manifest().files[0].size, 1 << 30);
    let (result, largest) = crate::test_alloc::largest_allocation(|| archive.read_file("big.bin"));
    assert!(
        matches!(result, Err(PackReadError::Decompress { chunk: 0, .. })),
        "{result:?}"
    );
    // the chunk decompress buffer is MAX_CHUNK_SIZE + 1
    assert!(
        largest <= MAX_CHUNK_SIZE as usize + 1,
        "read asked for {largest} bytes at once"
    );
}

// pack files that aren't regular files

#[test]
fn opening_a_directory_as_an_archive_isnt_a_file() {
    let err = TbpkArchive::open(&std::env::temp_dir(), Target::Client, &config(true)).err();
    assert!(
        matches!(err, Some(PackReadError::NotAFile { .. })),
        "{err:?}"
    );
}

#[cfg(unix)]
#[test]
fn a_fifo_pack_file_is_refused_without_blocking() {
    let fifo = Temp::new("pack.fifo");
    let made = std::process::Command::new("mkfifo").arg(&fifo.0).status();
    if !made.is_ok_and(|s| s.success()) {
        return;
    }
    // nothing ever writes to it: opening it for reading would block forever
    let err = TbpkArchive::open(&fifo.0, Target::Client, &config(true)).err();
    assert!(
        matches!(err, Some(PackReadError::NotAFile { .. })),
        "{err:?}"
    );
}

#[cfg(unix)]
#[test]
fn a_device_pack_file_is_refused() {
    for device in ["/dev/null", "/dev/zero", "/dev/urandom"] {
        let err = TbpkArchive::open(Path::new(device), Target::Client, &config(true)).err();
        assert!(
            matches!(err, Some(PackReadError::NotAFile { .. })),
            "{device}: {err:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_symlink_to_a_pack_is_followed() {
    // the player chose the path, so a link they made is theirs to make. only
    // dev directories refuse links, since their content may be an upload
    let bytes = rich_client();
    let real = Temp::new("real.tbpk");
    std::fs::write(&real.0, &bytes).unwrap();
    let link = Temp::new("link.tbpk");
    std::os::unix::fs::symlink(&real.0, &link.0).unwrap();
    assert!(TbpkArchive::open(&link.0, Target::Client, &config(true)).is_ok());
}

#[test]
fn empty_and_tiny_files_are_header_errors() {
    for len in [0usize, 1, 23, 24, 87] {
        let err = open_err(&vec![0u8; len]);
        assert!(
            matches!(err, PackReadError::Header { .. }),
            "{len}: {err:?}"
        );
    }
}

// physics settings. the writer copies the source's `[physics]` into both
// packs, and the reader checks them again: pack bytes are untrusted

/// a dev directory with one asset and `physics` appended to its manifest
fn physics_dir(physics: &str) -> Temp {
    let dir = Temp::new("physics");
    std::fs::create_dir_all(&dir.0).unwrap();
    std::fs::write(dir.0.join("a.txt"), b"a").unwrap();
    std::fs::write(
        dir.0.join("manifest.toml"),
        format!(
            "realm_id = 1\nowner_id = 1\npack_version = 1\naccess = \"free\"\n\
             [assets]\n\"self:a\" = \"a.txt\"\n{physics}"
        ),
    )
    .unwrap();
    dir
}

#[test]
fn physics_settings_go_into_both_packs_signed_or_not() {
    let dir = physics_dir("[physics]\ntick_rate = 30\ngravity = [1.0, -3.5, 0]\n");
    let expected = crate::pack::PhysicsV1 {
        tick_rate: 30,
        gravity: [1.0, -3.5, 0.0],
    };
    for target in [Target::Client, Target::Server] {
        for signed in [false, true] {
            let bytes = build(&dir.0.join("manifest.toml"), target, MIN_CHUNK_SIZE, signed);
            let archive = match open_with(&bytes, target, true).result {
                Ok(archive) => archive,
                Err(e) => panic!("{target:?} signed {signed}: {}", report(&e)),
            };
            assert_eq!(archive.manifest().physics, expected, "{target:?} {signed}");
            let source = crate::registry::TbpkSource::archive(std::sync::Arc::new(archive));
            assert_eq!(source.physics(), expected);
        }
    }
}

#[test]
fn a_manifest_without_physics_packs_the_defaults() {
    let opened = open(&rich_client());
    let archive = opened.result.unwrap();
    assert_eq!(
        archive.manifest().physics,
        crate::pack::PhysicsV1::default()
    );
}

#[test]
fn out_of_range_physics_in_a_pack_is_refused() {
    use crate::pack::{PhysicsSettingsError as E, PhysicsV1};
    use runtime_consts::physics::{MAX_GRAVITY, MAX_TICK_RATE, MIN_TICK_RATE};
    for (physics, is_expected) in [
        (
            PhysicsV1 {
                tick_rate: 0,
                ..PhysicsV1::default()
            },
            (|e| matches!(e, E::TickRateOutOfRange { tick_rate: 0 })) as fn(&E) -> bool,
        ),
        (
            PhysicsV1 {
                tick_rate: MIN_TICK_RATE - 1,
                ..PhysicsV1::default()
            },
            |e| matches!(e, E::TickRateOutOfRange { .. }),
        ),
        (
            PhysicsV1 {
                tick_rate: MAX_TICK_RATE + 1,
                ..PhysicsV1::default()
            },
            |e| matches!(e, E::TickRateOutOfRange { .. }),
        ),
        (
            PhysicsV1 {
                tick_rate: u32::MAX,
                ..PhysicsV1::default()
            },
            |e| matches!(e, E::TickRateOutOfRange { .. }),
        ),
        (
            PhysicsV1 {
                gravity: [0.0, f32::NAN, 0.0],
                ..PhysicsV1::default()
            },
            |e| matches!(e, E::GravityNotFinite { .. }),
        ),
        (
            PhysicsV1 {
                gravity: [f32::INFINITY, 0.0, 0.0],
                ..PhysicsV1::default()
            },
            |e| matches!(e, E::GravityNotFinite { .. }),
        ),
        (
            PhysicsV1 {
                gravity: [0.0, 0.0, f32::NEG_INFINITY],
                ..PhysicsV1::default()
            },
            |e| matches!(e, E::GravityNotFinite { .. }),
        ),
        (
            PhysicsV1 {
                gravity: [0.0, -(MAX_GRAVITY + 1.0), 0.0],
                ..PhysicsV1::default()
            },
            |e| matches!(e, E::GravityTooStrong { .. }),
        ),
        (
            PhysicsV1 {
                gravity: [f32::MAX; 3],
                ..PhysicsV1::default()
            },
            |e| matches!(e, E::GravityTooStrong { .. }),
        ),
    ] {
        let err = open_err(&edited(|parts| parts.manifest.physics = physics));
        match &err {
            PackReadError::InvalidPhysics { source } => {
                assert!(is_expected(source), "{physics:?}: {}", report(&err));
            }
            other => panic!("{physics:?}: {}", report(other)),
        }
    }
}

#[test]
fn physics_at_the_bounds_in_a_pack_opens() {
    use crate::pack::PhysicsV1;
    use runtime_consts::physics::{MAX_GRAVITY, MAX_TICK_RATE, MIN_TICK_RATE};
    for physics in [
        PhysicsV1 {
            tick_rate: MIN_TICK_RATE,
            gravity: [0.0; 3],
        },
        PhysicsV1 {
            tick_rate: MAX_TICK_RATE,
            gravity: [0.0, 0.0, -MAX_GRAVITY],
        },
        PhysicsV1 {
            tick_rate: 60,
            gravity: [-0.0, -0.0, -0.0],
        },
    ] {
        let opened = open(&edited(|parts| parts.manifest.physics = physics));
        match opened.result {
            Ok(archive) => assert_eq!(archive.manifest().physics, physics),
            Err(e) => panic!("{physics:?}: {}", report(&e)),
        }
    }
}

#[test]
fn physics_is_covered_by_the_signature() {
    let dir = rich_dir();
    let signed = build(
        &dir.0.join("manifest.toml"),
        Target::Client,
        MIN_CHUNK_SIZE,
        true,
    );
    let mut parts = Parts::of(&signed);
    // still in range, so only the signature can catch it
    parts.manifest.physics.gravity = [0.0, -1.0, 0.0];
    let err = open_err(&parts.assemble());
    assert!(
        matches!(err, PackReadError::PackSignatureInvalid { .. }),
        "{}",
        report(&err)
    );
}
