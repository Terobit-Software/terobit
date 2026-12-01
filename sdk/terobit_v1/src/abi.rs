//! Conversions between Rust sizes and the 32 bit values wasm passes.
//!
//! The host ABI carries guest pointers, lengths and ids as `i32`/`u32`. On
//! wasm32 every `usize` is 32 bits, so these are exact there; off wasm32 (docs,
//! tests, tooling) they saturate instead of wrapping, which no real buffer
//! reaches.

/// `n` as a `u32`, saturating at `u32::MAX`.
pub fn u32_of(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// `n` as the `i32` a host call takes for a length or count.
pub fn i32_of(n: usize) -> i32 {
    u32_of(n).cast_signed()
}

/// the guest address `ptr` as a `u32`.
pub fn addr_u32<T>(ptr: *const T) -> u32 {
    u32_of(ptr.addr())
}

/// a non-negative `i32` from the host (an id, row count or hit count) as a
/// `usize`. callers check for negative error codes first.
pub const fn usize_of(n: i32) -> usize {
    n.cast_unsigned() as usize
}
