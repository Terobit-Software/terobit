//! Reading any entity by handle, and dropping read-only handles. See
//! [`crate::handles`] for the `HANDLE_*` codes.

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "terobit_v1")]
unsafe extern "C" {
    /// Copies one component of the entity a handle names into guest memory,
    /// in the layout `SPAWN` uses. Works for the module's own handles and
    /// for read-only ones from physics queries.
    ///
    /// `fn(i32, i32, i32, i32, i32)` -> `i32`
    ///
    /// (slot, generation, component id, out pointer, out length, which must
    /// be the component's size) -> (bytes written, 0 if the entity doesn't
    /// have the component, or an error)
    ///
    /// Errors: `HANDLE_OUT_OF_BOUNDS`, `HANDLE_BAD_LENGTH`,
    /// `HANDLE_UNKNOWN_COMPONENT`, `HANDLE_STALE`, `HANDLE_UNAVAILABLE`.
    pub fn handle_get(
        slot: i32,
        generation: i32,
        component: i32,
        out_ptr: i32,
        out_len: i32,
    ) -> i32;

    /// Drops a read-only handle. Its slot is freed and the handle goes
    /// stale; the next query hit on the entity hands out a new one. The
    /// module gets no despawn notice for it.
    ///
    /// `fn(i32, i32)` -> `i32`
    ///
    /// (slot, generation) -> (0, or an error)
    ///
    /// Errors: `HANDLE_STALE`, `HANDLE_NOT_FOREIGN` (it's one of the module's
    /// own; despawn those with a command), `HANDLE_UNAVAILABLE`.
    pub fn handle_release(slot: i32, generation: i32) -> i32;
}
