use runtime_consts::sandbox::WASM_MEMORY_LIMIT;
use wasmtime::{StoreLimits, StoreLimitsBuilder};

/// one module's per-store state
pub struct HostState {
    /// caps how far this module's memory can grow, see [`WASM_MEMORY_LIMIT`]
    pub(crate) limits: StoreLimits,
}

impl HostState {
    pub(crate) fn new() -> Self {
        Self {
            limits: StoreLimitsBuilder::new()
                .memory_size(WASM_MEMORY_LIMIT)
                .build(),
        }
    }
}
