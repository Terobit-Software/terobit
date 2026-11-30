//! DIRECT query crosspoints. See [`crate::ecs::direct`] for the flow, the
//! byte layouts and what every `DIRECT_*` code means.
//!
//! Pointers and lengths are guest memory addresses and byte counts. Rows,
//! counts and ids are read as unsigned; a negative one is out of range. No
//! call writes guest memory unless it returns success.

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "terobit_v1")]
unsafe extern "C" {
    /// Registers a query, or finds the one already registered with the same
    /// terms.
    ///
    /// `fn(i32, i32)` -> `i32`
    ///
    /// (pointer to a [`QueryTerm`](crate::ecs::direct::QueryTerm) list, its
    /// byte length) -> (query id `>= 0`, or an error)
    ///
    /// Errors: `OUT_OF_BOUNDS`, `BAD_LENGTH` (not a whole number of terms, or
    /// more than `MAX_QUERY_TERMS`), `BAD_TERM`, `UNKNOWN_COMPONENT`,
    /// `DUPLICATE_COMPONENT`, `CONFLICTING_ACCESS`, `TOO_MANY_QUERIES`.
    pub fn query_register(terms_ptr: i32, terms_len: i32) -> i32;

    /// Binds a view of the rows matching `query` right now, replacing the
    /// query's view from earlier in this stage. The view's id is `query`.
    ///
    /// `fn(i32)` -> `i32`
    ///
    /// (query id) -> (row count `>= 0`, or an error)
    ///
    /// Errors: `UNKNOWN_QUERY`, `UNAVAILABLE`.
    pub fn view_bind(query: i32) -> i32;

    /// Writes the [`Handle`](crate::handles::Handle) of one row.
    ///
    /// `fn(i32, i32, i32)` -> `i32`
    ///
    /// (view id, row, pointer to 8 bytes) -> (`DIRECT_OK`, or an error)
    ///
    /// Errors: `STALE_VIEW`, `ROW_OUT_OF_RANGE`, `OUT_OF_BOUNDS`.
    pub fn row_handle(view: i32, row: i32, out_ptr: i32) -> i32;

    /// Copies one component of one row into guest memory. The query must
    /// declare Read or Write of it.
    ///
    /// `fn(i32, i32, i32, i32, i32)` -> `i32`
    ///
    /// (view id, row, component id, out pointer, out length, which must be the
    /// component's size) -> (`DIRECT_OK`, or an error)
    ///
    /// Errors: `STALE_VIEW`, `UNKNOWN_COMPONENT`, `NOT_IN_QUERY`,
    /// `ROW_OUT_OF_RANGE`, `BAD_LENGTH`, `OUT_OF_BOUNDS`, `ROW_GONE`,
    /// `UNAVAILABLE`.
    pub fn get(view: i32, row: i32, component: i32, out_ptr: i32, out_len: i32) -> i32;

    /// Replaces one component of one row with the bytes at `in_ptr`, checked
    /// exactly as `SPAWN` checks them. The query must declare Write of it.
    /// The change is stamped like any Bevy write, so change detection sees it.
    ///
    /// `fn(i32, i32, i32, i32, i32)` -> `i32`
    ///
    /// (view id, row, component id, in pointer, in length, which must be the
    /// component's size) -> (`DIRECT_OK`, or an error)
    ///
    /// Errors: `STALE_VIEW`, `UNKNOWN_COMPONENT`, `NOT_IN_QUERY`,
    /// `NOT_WRITABLE`, `ROW_OUT_OF_RANGE`, `BAD_LENGTH`, `OUT_OF_BOUNDS`,
    /// `BAD_COMPONENT`, `ROW_GONE`, `UNAVAILABLE`.
    pub fn set(view: i32, row: i32, component: i32, in_ptr: i32, in_len: i32) -> i32;

    /// [`get`] for rows `first_row..first_row + count`, written back to back.
    /// All or nothing: on an error nothing is written.
    ///
    /// `fn(i32, i32, i32, i32, i32, i32)` -> `i32`
    ///
    /// (view id, component id, first row, row count, out pointer, out length,
    /// which must be `count` times the component's size) -> (`DIRECT_OK`, or
    /// an error)
    ///
    /// Errors: as [`get`], and `RANGE_TOO_LARGE` past `MAX_RANGE_ROWS`.
    pub fn get_range(
        view: i32,
        component: i32,
        first_row: i32,
        count: i32,
        out_ptr: i32,
        out_len: i32,
    ) -> i32;

    /// [`set`] for rows `first_row..first_row + count`, read back to back.
    /// All or nothing: every value and row is checked before any is written.
    ///
    /// `fn(i32, i32, i32, i32, i32, i32)` -> `i32`
    ///
    /// (view id, component id, first row, row count, in pointer, in length,
    /// which must be `count` times the component's size) -> (`DIRECT_OK`, or
    /// an error)
    ///
    /// Errors: as [`set`], and `RANGE_TOO_LARGE` past `MAX_RANGE_ROWS`.
    pub fn set_range(
        view: i32,
        component: i32,
        first_row: i32,
        count: i32,
        in_ptr: i32,
        in_len: i32,
    ) -> i32;
}
