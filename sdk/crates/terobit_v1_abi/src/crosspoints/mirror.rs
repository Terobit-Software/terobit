//! MIRROR query crosspoints. See [`crate::ecs::mirror`] for the header layout,
//! the sync and writeback rules and the `MIRROR_*` codes.

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "terobit_v1")]
unsafe extern "C" {
    /// Mirrors a registered query into the header at `header_ptr`, then syncs
    /// it right away. Registering a mirrored query again moves it to the new
    /// header and resyncs every row.
    ///
    /// `fn(i32, i32)` -> `i32`
    ///
    /// (query id from `query_register`, pointer to a
    /// [`MirrorHeader`](crate::ecs::mirror::MirrorHeader)) -> (`DIRECT_OK`, or
    /// an error)
    ///
    /// The HOST may call
    /// [`MIRROR_RESERVE_ENDPOINT`](crate::endpoints::MIRROR_RESERVE_ENDPOINT)
    /// during this call.
    ///
    /// Errors: `UNKNOWN_QUERY`, `UNAVAILABLE` (also when called from inside
    /// the reserve export), and every error a sync can report:
    /// `MIRROR_BAD_HEADER`, `MIRROR_TOO_MANY_ROWS`, `MIRROR_TOO_MANY_BYTES`,
    /// `MIRROR_RESERVE_FAILED`. The query stays mirrored after a sync error;
    /// the next sync retries.
    pub fn mirror_register(query: i32, header_ptr: i32) -> i32;
}
