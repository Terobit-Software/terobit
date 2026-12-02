//! Size conversions for pack offsets and counts.
//!
//! Every value passed through here is already bounded by a format limit: a
//! chunk holds at most `MAX_CHUNK_SIZE` (16 MiB), file and chunk counts are
//! checked against the manifest limits, and offsets are checked against the
//! pack's length before they are used. These saturate rather than wrap, so a
//! value that somehow broke its bound stays out of range instead of aliasing
//! a valid one.

/// `n` as a `u32`, saturating at `u32::MAX`.
pub fn u32_of(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// `n` as a `usize`, saturating at `usize::MAX`.
pub fn usize_of(n: u64) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}
