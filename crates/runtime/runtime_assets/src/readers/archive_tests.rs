//! `TbpkArchive` tests: packs built by the real writer read back byte for
//! byte, one test per rejection, and random corruption that must only ever
//! produce errors

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ed25519_dalek::SigningKey;
use runtime_consts::integrity::CHUNK;
use runtime_consts::pack::{
    CHUNK_CACHE_BYTES, DEFAULT_CHUNK_SIZE, HEADER_LEN, MAX_CHUNK_SIZE, MAX_MANIFEST_LEN,
    MAX_SIGNATURE_LEN, MIN_CHUNK_SIZE, TOC_LEN,
};

use super::*;
use crate::pack::writers::{PackSigner, PackWriter};
use crate::pack::{
    AssetEntry, Certificate, ChunkEntry, FileEntry, FileLocation, IndexRef, Purpose, TbManifest,
};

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

fn signer() -> PackSigner {
    let key = SigningKey::from_bytes(&[7; 32]);
    let cert = Certificate::new(
        Purpose::Pack,
        key.verifying_key().to_bytes(),
        [0; 8],
        [0; 64],
    );
    PackSigner::new(key, cert).unwrap()
}

/// builds a pack with the real writer and returns its bytes
fn build(manifest: &Path, target: Target, chunk_size: u32, signed: bool) -> Vec<u8> {
    let mut writer = PackWriter::new().with_chunk_size(chunk_size).unwrap();
    if signed {
        writer = writer.with_signer(signer());
    }
    writer.load_manifest(manifest.to_path_buf()).unwrap();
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

/// step 1 behavior: signed packs are read without verifying them. the
/// default config, which refuses them, has its own tests
fn config(allow_unsigned: bool) -> RuntimePackConfig {
    let mut config = RuntimePackConfig::default();
    config.set_allow_unsigned(allow_unsigned);
    config.set_require_verified_signature(false);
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
        assert_eq!(archive.signature_raw().is_some(), signed);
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
fn signed_pack_is_accepted_but_not_verified() {
    let bytes = build(&basic1(), Target::Client, DEFAULT_CHUNK_SIZE, true);
    let opened = open_with(&bytes, Target::Client, false);
    let archive = opened.result.as_ref().unwrap();
    assert!(
        archive
            .signature_raw()
            .is_some_and(|s| s.starts_with(b"TBSG"))
    );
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
        self.assemble_with_index(index)
    }

    fn assemble_with_index(mut self, index: Vec<u8>) -> Vec<u8> {
        self.manifest.index = IndexRef {
            len: index.len() as u64,
            hash: blake3::derive_key(INDEX, &index),
        };
        let manifest = TbManifest::encode(self.manifest).unwrap().raw;
        lay_out(&manifest, &self.signature, &index, &self.data)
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

/// truncated, with the header's body_len fixed to match, so the reader gets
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
        t.signature_len = MAX_SIGNATURE_LEN + 1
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
        p.manifest.files[1].path = p.manifest.files[0].path.clone()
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
        p.manifest.assets[1].id = p.manifest.assets[0].id.clone()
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
    let err = open_err(&parts.assemble_with_index(index));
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
    let err = open_err(&parts.assemble_with_index(vec![0xff; 8]));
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
            p.index.chunks[1].offset = p.index.chunks[0].offset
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
    let mut rng = Rng(0xc0ffee);
    for _ in 0..300 {
        let mut bad = bytes.clone();
        for _ in 0..1 + rng.below(4) {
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

// signature gate

/// signatures aren't verified until pack loading step 3, so the default
/// config refuses every signed pack
#[test]
fn signed_pack_is_rejected_by_the_default_config() {
    let bytes = build(&basic1(), Target::Client, DEFAULT_CHUNK_SIZE, true);
    let file = Temp::new("signed_default.tbpk");
    std::fs::write(&file.0, &bytes).unwrap();
    let err = TbpkArchive::open(&file.0, Target::Client, &RuntimePackConfig::default()).err();
    assert!(
        matches!(err, Some(PackReadError::SignatureNotVerified { .. })),
        "{err:?}"
    );
    let message = err.map(|e| e.to_string()).unwrap_or_default();
    assert!(message.contains("can't check signatures yet"), "{message}");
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

    let mut bad = bytes.clone();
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
