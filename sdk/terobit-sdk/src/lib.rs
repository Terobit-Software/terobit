#![allow(unsafe_code)]
//! The developer SDK for the Terobit Platform. Helps developers have an easy
//! way to access the host engine.

/// The major version that this module requests. Should match `Cargo.toml`.
#[unsafe(no_mangle)]
pub static VERSION_MAJOR: u16 = 0;

/// The minor version that this module requests. Should match `Cargo.toml`.
#[unsafe(no_mangle)]
pub static VERSION_MINOR: u16 = 1;

/// The patch version that this module requests. Should match `Cargo.toml`.
#[unsafe(no_mangle)]
pub static VERSION_PATCH: u16 = 0;
