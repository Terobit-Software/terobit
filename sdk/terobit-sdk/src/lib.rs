#![allow(unsafe_code)]
//! The developer SDK for the Terobit Platform. Helps developers have an easy
//! way to access the host engine.

// Lets `::terobit_sdk::...` paths emitted by our derive macros resolve inside
// this crate too (e.g. in its own tests).
extern crate self as terobit_sdk;

pub mod ecs;
pub mod prelude;

/// The major version that this module requests. Should match `Cargo.toml`.
#[unsafe(no_mangle)]
static VERSION_MAJOR: u16 = 0;

/// The minor version that this module requests. Should match `Cargo.toml`.
#[unsafe(no_mangle)]
static VERSION_MINOR: u16 = 1;

/// The patch version that this module requests. Should match `Cargo.toml`.
#[unsafe(no_mangle)]
static VERSION_PATCH: u16 = 0;
