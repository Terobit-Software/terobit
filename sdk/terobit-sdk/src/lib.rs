#![allow(unsafe_code)]
//! The developer SDK for the Terobit Platform. Helps developers have an easy
//! way to access the host engine.

// Lets `::terobit_sdk::...` paths emitted by our derive macros resolve inside
// this crate too (e.g. in its own tests).
extern crate self as terobit_sdk;

pub mod ecs;
pub mod prelude;

/// Parses one part of this crate's `Cargo.toml` version at compile time.
const fn parse_version_part(part: &str) -> u16 {
    match u16::from_str_radix(part, 10) {
        Ok(v) => v,
        Err(_) => panic!("a crate version part is not a valid u16"),
    }
}

/// The major version that this module requests, from `Cargo.toml`.
static VERSION_MAJOR: u16 = parse_version_part(env!("CARGO_PKG_VERSION_MAJOR"));

/// The minor version that this module requests, from `Cargo.toml`.
static VERSION_MINOR: u16 = parse_version_part(env!("CARGO_PKG_VERSION_MINOR"));

/// The patch version that this module requests, from `Cargo.toml`.
static VERSION_PATCH: u16 = parse_version_part(env!("CARGO_PKG_VERSION_PATCH"));

#[unsafe(no_mangle)]
/// Returns the version to the host that the sdk requests.
pub extern "C" fn __terobit_version_major() -> u16 {
    VERSION_MAJOR
}
