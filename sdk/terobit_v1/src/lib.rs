//! This is the WASM (guest) side SDK for v1.

#![allow(
    unsafe_code,
    reason = "the guest SDK owns the wasm FFI boundary: `no_mangle` exports and raw host memory"
)]

pub use terobit_v1_macros::main;

/// attributes that mark a function to run at one of the update stages
pub mod update {
    pub use terobit_v1_macros::{post_physics, post_render, pre_physics, pre_render};
}

/// timing for the current frame
pub mod frame_info;

mod log;
pub use log::*;

mod window;
pub use window::*;

/// the common imports for a module
pub mod prelude;

/// entities, components, commands and queries
pub mod ecs;

pub mod physics;

mod abi;

/// Host functions are wasm imports from `terobit_v1`, which only exist inside
/// the sandbox. Off wasm32 the SDK still compiles (for docs, tests and
/// tooling), but calling one panics.
#[cfg(not(target_arch = "wasm32"))]
#[track_caller]
#[allow(
    clippy::panic,
    reason = "host calls cannot work off wasm32; failing loudly is the contract"
)]
pub(crate) fn outside_sandbox(function: &str) {
    panic!(
        "`{function}` calls the terobit host, which only exists when the module runs as wasm32 inside terobit"
    )
}
