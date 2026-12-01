//! Conversions to the 32 bit values the guest ABI carries.
//!
//! Guest pointers, offsets, row counts and ids are all bounded by a module's
//! linear memory (at most `WASM_MEMORY_LIMIT`, far under 4 GiB), so these never
//! saturate in practice; saturating instead of wrapping keeps an impossible
//! value out of bounds rather than aliasing a real one.

/// `n` as a `u32`, saturating at `u32::MAX`.
pub fn u32_of(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// `n` as the `i32` a guest call returns for a count or length.
pub fn i32_of(n: usize) -> i32 {
    i32::try_from(n).unwrap_or(i32::MAX)
}

/// `n` as an `i64`, for bounds checks against guest pointers.
pub fn i64_of(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

/// `n` as a `usize`, saturating at `usize::MAX`.
pub fn usize_of(n: u64) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}
