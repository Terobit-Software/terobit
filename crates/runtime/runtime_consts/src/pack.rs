use crate::units::{KIB, MIB};

/// size of the common header in bytes. fixed width, so it never depends on the
/// struct layout
pub const HEADER_LEN: u32 = 24;
/// common header flag bits this build understands. none are defined in v1 of
/// any format, so any set bit is rejected
pub const KNOWN_HEADER_FLAGS: u16 = 0;

/// format version of `.tbpk` packs this build reads and writes
pub const TBPK_CURRENT_VERSION: u16 = 1;
/// format version of `.tbman` manifests this build reads and writes
pub const TBMAN_CURRENT_VERSION: u16 = 1;
/// format version of `.tbsig` signatures this build reads and writes
pub const TBSIG_CURRENT_VERSION: u16 = 1;
/// format version of `.tblic` licenses this build reads and writes
pub const TBLIC_CURRENT_VERSION: u16 = 1;

/// size of the table of contents in bytes, right after the common header
pub const TOC_LEN: u64 = 64;
/// most bytes the manifest section can take
pub const MAX_MANIFEST_LEN: u64 = 64 * MIB;
/// most bytes the signature section can take, 0 means unsigned
pub const MAX_SIGNATURE_LEN: u64 = 4 * KIB;
/// smallest chunk size a reader accepts
#[allow(
    clippy::cast_possible_truncation,
    reason = "const; asserted to fit below"
)]
pub const MIN_CHUNK_SIZE: u32 = (64 * KIB) as u32;
/// largest chunk size a reader accepts
#[allow(
    clippy::cast_possible_truncation,
    reason = "const; asserted to fit below"
)]
pub const MAX_CHUNK_SIZE: u32 = (16 * MIB) as u32;
/// chunk size the v1 pack tool writes
#[allow(
    clippy::cast_possible_truncation,
    reason = "const; asserted to fit below"
)]
pub const DEFAULT_CHUNK_SIZE: u32 = MIB as u32;
const _: () = assert!(16 * MIB <= u32::MAX as u64);

/// whether readers accept `chunk_size`: a power of two from `MIN_CHUNK_SIZE`
/// to `MAX_CHUNK_SIZE`. the writer, pkgen and the reader all use this one rule
#[must_use]
pub const fn is_valid_chunk_size(chunk_size: u32) -> bool {
    chunk_size.is_power_of_two() && chunk_size >= MIN_CHUNK_SIZE && chunk_size <= MAX_CHUNK_SIZE
}
/// most decompressed, verified chunk bytes one open pack keeps in memory, so
/// small files sharing a chunk don't each decompress it.
///
/// 64 chunks at the default chunk size, which holds every shared small-file
/// chunk a typical scene loads at once, and still 4 of the largest chunks a
/// reader accepts. it's per pack and only one pack is loaded at a time, so this
/// is the cap
pub const CHUNK_CACHE_BYTES: u64 = 64 * MIB;
/// files this size or bigger start their own chunks when writing
pub const LARGE_FILE_THRESHOLD: u64 = 256 * KIB;

/// zstd level used to compress chunks in packs whose manifest is v1
pub const ZSTD_LEVEL: i32 = 5;
/// a chunk is stored compressed only if zstd saves at least this percent of its
/// raw bytes
pub const MIN_COMPRESSION_SAVINGS_PERCENT: u64 = 20;

/// most bytes a whole pack path can take
pub const MAX_PATH_LEN: usize = 255;
/// most segments a pack path can have
pub const MAX_PATH_SEGMENTS: usize = 16;
/// most bytes one pack path segment can take
pub const MAX_SEGMENT_LEN: usize = 64;
/// names windows reserves, with or without an extension. `com0` and `lpt0`
/// are on microsoft's current list too. the superscript forms (`com¹`) can't
/// pass the path character rule anyway
pub const RESERVED_NAMES: [&str; 24] = [
    "con", "prn", "aux", "nul", "com0", "com1", "com2", "com3", "com4", "com5", "com6", "com7",
    "com8", "com9", "lpt0", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// the only handle namespace supported for now
pub const SELF_NAMESPACE: &str = "self";
/// the manifest a dev directory is read from, at its root
pub const DEV_MANIFEST_FILE: &str = "manifest.toml";
/// extension every module file must have
pub const MODULE_EXTENSION: &str = ".wasm";
/// name of the bevy asset source packs are served from, `pack://<pack path>`
pub const PACK_ASSET_SOURCE: &str = "pack";
