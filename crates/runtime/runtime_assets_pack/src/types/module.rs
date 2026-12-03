//! Module

/// A singular compiled module. Very similar to a plain `.wasm` file.
pub struct ModuleV1 {
    /// The version of the module type is first. Statically 1 for this module.
    type_version: u16,
    /// The length of `wasm_data` in bytes.
    wasm_data_len: u64,
    /// The wasm file encoded in `u8` bytes.
    wasm_data: Vec<u8>,
}
