//! A valid built pack (basic1, the rich test pack or a golden pack),
//! structurally edited, then opened and every file read. See
//! `runtime_assets::fuzz`.

#![no_main]

use libfuzzer_sys::fuzz_target;
use runtime_assets::fuzz::{PackReadInput, pack_read};

#[path = "alloc_cap.rs"]
mod alloc_cap;

fuzz_target!(|input: PackReadInput| {
    alloc_cap::capped(|| pack_read(&input));
});
