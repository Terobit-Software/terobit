//! Arbitrary bytes as a whole `.tbpk`, opened under every config and, if it
//! opens, read in full. See `runtime_assets::fuzz`.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "alloc_cap.rs"]
mod alloc_cap;

fuzz_target!(|data: &[u8]| {
    alloc_cap::capped(|| runtime_assets::fuzz::pack_open(data));
});
