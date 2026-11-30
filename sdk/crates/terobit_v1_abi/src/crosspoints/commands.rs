#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "terobit_v1")]
unsafe extern "C" {
    /// Asks the host to read and apply the command buffer now, instead of
    /// waiting for the end of the cycle. The guest clears the buffer after
    /// this returns, whether or not it was applied.
    ///
    /// `fn(i32, i32)` -> `i32`
    ///
    /// (pointer to command buffer in guest memory, byte length of buffer) ->
    /// (status code, one of `crate::commands::STATUS_*`)
    ///
    /// The host also writes the full [`CommandStatus`](crate::commands::CommandStatus).
    /// See [`crate::commands`] for the buffer layout.
    pub fn flush_commands(ptr: i32, len: i32) -> i32;
}
