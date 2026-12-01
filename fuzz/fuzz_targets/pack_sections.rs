//! Raw bytes straight into one decoder: the common header, the table of
//! contents, a manifest, an index or a signature section. See
//! `runtime_assets::fuzz`.

#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "alloc_cap.rs"]
mod alloc_cap;

fuzz_target!(|data: &[u8]| {
    alloc_cap::capped(|| runtime_assets::fuzz::pack_sections(data));
});
