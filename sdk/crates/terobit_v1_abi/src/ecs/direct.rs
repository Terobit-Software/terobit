//! DIRECT query mode: the GUEST reads and writes components of its own
//! entities through host calls (see [`crate::crosspoints::query`]).
//!
//! # Flow
//!
//! 1. register: `query_register` takes a list of [`QueryTerm`]s and returns a
//!    query id. Registering the same list again returns the same id. A module
//!    may register at most [`MAX_MODULE_QUERIES`] distinct queries.
//! 2. bind: `view_bind(query)` resolves the rows that match the query right now
//!    and returns how many there are. The view's id is the query id.
//! 3. access: `row_handle`, `get`, `set`, `get_range` and `set_range` read or
//!    write one row, or a run of rows, of that view.
//!
//! # Visibility
//!
//! A query only matches entities this module spawned that are still bound to
//! one of its handles. Host entities and other modules' entities are never
//! rows. Rows are in ascending [`Handle::slot`](crate::handles::Handle::slot)
//! order.
//!
//! # Views only last one stage
//!
//! The HOST clears every view when the stage (or `main`) returns and whenever a
//! command buffer is applied, flushes included, since applying it changes the
//! world. Using a cleared view returns [`DIRECT_STALE_VIEW`]; bind it again.
//! Binding a query again in the same stage replaces its view.
//!
//! # Byte layouts
//!
//! `get` and `set` copy one whole component, in exactly the layout `SPAWN` and
//! `INSERT` use (see [`crate::ecs::components`]):
//!
//! | id | component          | bytes |
//! |----|--------------------|-------|
//! | 1  | `Transform`        | 40    |
//! | 2  | `Mesh`             | 16    |
//! | 3  | `Color`            | 16    |
//! | 4  | `Camera`           | 12    |
//! | 5  | `DirectionalLight` | 20    |
//!
//! The ranged calls copy `count` of them back to back, with no padding.
//! `set` validates exactly as `SPAWN` and `INSERT` do. `get` returns what the
//! HOST holds now, so it may differ from what was last set (a `Transform`'s
//! rotation comes back normalized, an unused mesh size comes back as 0).
//!
//! # Status codes
//!
//! Every call returns an `i32`. `query_register` returns a query id and
//! `view_bind` a row count, both `>= 0`, on success; the others return
//! [`DIRECT_OK`]. A negative value is one of the `DIRECT_*` errors below.
//! Nothing is written to guest memory on an error. A trap only comes from a
//! guest without an exported `memory`.
//!
//! | code | name                       | meaning                                                      |
//! |------|----------------------------|--------------------------------------------------------------|
//! | 0    | [`DIRECT_OK`]              | done                                                         |
//! | -1   | [`DIRECT_OUT_OF_BOUNDS`]   | a pointer and length run outside guest memory                |
//! | -2   | [`DIRECT_BAD_LENGTH`]      | a length is negative, not what the component or term list needs |
//! | -3   | [`DIRECT_BAD_TERM`]        | a term's access isn't one of the `ACCESS_*` values           |
//! | -4   | [`DIRECT_UNKNOWN_COMPONENT`] | a component id isn't one this HOST knows                   |
//! | -5   | [`DIRECT_DUPLICATE_COMPONENT`] | a term list names a component twice                      |
//! | -6   | [`DIRECT_CONFLICTING_ACCESS`] | a term list asks for Read and Write of one component      |
//! | -7   | [`DIRECT_TOO_MANY_QUERIES`] | the module already registered [`MAX_MODULE_QUERIES`]        |
//! | -8   | [`DIRECT_UNKNOWN_QUERY`]   | no query has this id                                         |
//! | -9   | [`DIRECT_STALE_VIEW`]      | the view isn't bound in this stage, or was cleared by a flush |
//! | -10  | [`DIRECT_ROW_OUT_OF_RANGE`] | a row, or a range of rows, runs past the view               |
//! | -11  | [`DIRECT_NOT_IN_QUERY`]    | the query didn't declare Read or Write of the component      |
//! | -12  | [`DIRECT_NOT_WRITABLE`]    | `set` of a component the query declared Read, not Write      |
//! | -13  | [`DIRECT_BAD_COMPONENT`]   | `set` data is out of range, the same checks as `SPAWN`       |
//! | -14  | [`DIRECT_ROW_GONE`]        | the row's entity, or its component, is gone since the bind   |
//! | -15  | [`DIRECT_RANGE_TOO_LARGE`] | a range asks for more than [`MAX_RANGE_ROWS`] rows           |
//! | -16  | [`DIRECT_UNAVAILABLE`]     | the world can't be reached right now                         |
//!
//! Codes -17 to -22 are MIRROR codes, see [`crate::ecs::mirror`]. A future
//! HOST may return codes not listed here; treat them as errors.
//!
//! # Modes
//!
//! A query id doesn't depend on the mode it is read in. MIRROR mode (see
//! [`crate::ecs::mirror`]) mirrors the same ids through `mirror_register`,
//! and inlined builtins will be extra component ids.

/// One term of a query: what access the query needs to one component.
///
/// | bytes      | field                                  |
/// |------------|----------------------------------------|
/// | `u32` (LE) | `access`, one of the `ACCESS_*` consts |
/// | `u32` (LE) | `component`, a component id            |
///
/// A term list is a run of these, [`QUERY_TERM_LEN`] bytes each, at most
/// [`MAX_QUERY_TERMS`]. It may be empty, which matches every entity the module
/// owns. A tuple like `Write<(Transform, Mesh)>` is one term per component.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, bytemuck::Pod, bytemuck::Zeroable)]
pub struct QueryTerm {
    /// one of the `ACCESS_*` values
    pub access: u32,
    /// the component's id
    pub component: u32,
}

/// Byte length of [`QueryTerm`].
pub const QUERY_TERM_LEN: usize = core::mem::size_of::<QueryTerm>();

const _: () = assert!(QUERY_TERM_LEN == 8);

/// The entity must have the component; it can't be read or written.
pub const ACCESS_WITH: u32 = 0;
/// The entity must have the component; it can be read with `get`.
pub const ACCESS_READ: u32 = 1;
/// The entity must have the component; it can be read and written.
pub const ACCESS_WRITE: u32 = 2;

/// Max terms in one query.
pub const MAX_QUERY_TERMS: usize = 32;
/// Max distinct queries one module may register.
pub const MAX_MODULE_QUERIES: usize = 256;
/// Max rows one `get_range` or `set_range` call may copy.
pub const MAX_RANGE_ROWS: usize = 1_024;

/// the call succeeded
pub const DIRECT_OK: i32 = 0;
/// a pointer and length reach outside guest memory
pub const DIRECT_OUT_OF_BOUNDS: i32 = -1;
/// a length doesn't match what the call needs
pub const DIRECT_BAD_LENGTH: i32 = -2;
/// a query term has an unknown access
pub const DIRECT_BAD_TERM: i32 = -3;
/// a component id isn't known
pub const DIRECT_UNKNOWN_COMPONENT: i32 = -4;
/// a query names the same component twice
pub const DIRECT_DUPLICATE_COMPONENT: i32 = -5;
/// a query asks for two accesses to one component
pub const DIRECT_CONFLICTING_ACCESS: i32 = -6;
/// the module has registered `MAX_MODULE_QUERIES` already
pub const DIRECT_TOO_MANY_QUERIES: i32 = -7;
/// the query id was never registered
pub const DIRECT_UNKNOWN_QUERY: i32 = -8;
/// the view was bound in an earlier stage
pub const DIRECT_STALE_VIEW: i32 = -9;
/// the row is past the bound rows
pub const DIRECT_ROW_OUT_OF_RANGE: i32 = -10;
/// the component isn't one of the query's terms
pub const DIRECT_NOT_IN_QUERY: i32 = -11;
/// the component's term isn't `ACCESS_WRITE`
pub const DIRECT_NOT_WRITABLE: i32 = -12;
/// a written component value is invalid
pub const DIRECT_BAD_COMPONENT: i32 = -13;
/// the row's entity was despawned or lost the component
pub const DIRECT_ROW_GONE: i32 = -14;
/// a range has more than `MAX_RANGE_ROWS` rows
pub const DIRECT_RANGE_TOO_LARGE: i32 = -15;
/// the call isn't available in this stage
pub const DIRECT_UNAVAILABLE: i32 = -16;
