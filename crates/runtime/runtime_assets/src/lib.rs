//! Realm packs: the `.tbpk` format, writing packs, reading and verifying
//! them, and serving their files to bevy as assets.

/// the pack formats, and with the `writer` feature, building packs
pub mod pack;

mod readers;
pub use readers::*;

/// loaded packs and the `pack://` asset source
pub mod registry;

pub mod module_imports;

mod convert;

#[cfg(test)]
#[allow(unsafe_code, reason = "a GlobalAlloc impl is unsafe by definition")]
mod test_alloc;
