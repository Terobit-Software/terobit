//! Contains type definitions for the versions of the `ModuleV*`. Across the
//! board, there is only V1 versions because this engine is in very early
//! development, so versions past 1 do not make sense yet.
//!
//! Defined as `.tbmd` in binary, while its raw form is a `.wasm` entry.

use crate::types::ResourceV1;

/// A singular compiled module. Very similar to a plain `.wasm` file.
pub struct ModuleV1 {
    /// The version of the module type is first. Statically 1 for this module.
    pub type_version: u16,
    /// The wasm file encoded in `u8` bytes.
    pub wasm_data: [u8],
}

impl ResourceV1 for ModuleV1 {
    fn data_length(&self) -> u64 {
        self.wasm_data.len() as u64
    }

    fn data(&self) -> &[u8] {
        &self.wasm_data
    }
}
