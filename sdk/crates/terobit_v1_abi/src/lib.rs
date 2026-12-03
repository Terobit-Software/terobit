//! This crate defines the types, variables, and conventions
//! passed between the HOST (wasmtime) and the GUEST (wasm/sdk).

// this is important, because std is not in languages other than rust
#![no_std]

/// names of the exports the HOST calls on the GUEST
pub mod endpoints;

#[allow(
    unsafe_code,
    reason = "host imports are `unsafe extern` blocks by definition"
)]
pub mod crosspoints;
