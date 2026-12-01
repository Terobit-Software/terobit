//! MIRROR query mode: the GUEST keeps a copy of a query's rows in its own
//! memory. The HOST brings the copy up to date before every stage and writes
//! the GUEST's changes back after it.
//!
//! A MIRROR query is a DIRECT query (see [`crate::ecs::direct`]) registered
//! with `query_register` first: same terms, same ids, same visibility (only
//! the module's own entities). One query can be used in both modes.
//!
//! # Flow
//!
//! 1. the GUEST lays out a [`MirrorHeader`] and its columns, then calls
//!    `mirror_register(query, header_ptr)` (see
//!    [`crate::crosspoints::mirror`]). The HOST syncs it right away, so it is
//!    usable in the same stage.
//! 2. before every stage, and after every `flush_commands`, the HOST syncs it:
//!    rows that started matching are appended, rows that stopped matching are
//!    swap-removed, then every row whose components changed since the last sync
//!    is copied in. Rows are NOT stable across syncs; the handle column is the
//!    identity.
//! 3. the GUEST edits Write columns in place and sets the row's dirty bit.
//! 4. after every stage (and at the start of every `flush_commands`, before its
//!    commands are applied) the HOST writes back: each dirty row of each Write
//!    column is checked exactly as DIRECT `set` checks it, applied, and its bit
//!    cleared. A bad row is skipped and counted.
//!
//! When the HOST needs more rows than `capacity`, it calls the GUEST's
//! [`MIRROR_RESERVE_ENDPOINT`](crate::endpoints::MIRROR_RESERVE_ENDPOINT),
//! which grows the columns and rewrites the header, then re-reads and checks
//! the whole header.
//!
//! # The header is re-read every time
//!
//! The GUEST may change any byte of its mirror at any time. The HOST re-reads
//! and checks the header before every sync and every writeback, and never uses
//! a value from an earlier read. It only reads GUEST fields and only writes
//! HOST fields.
//!
//! # Header
//!
//! [`MIRROR_HEADER_LEN`] bytes, then `term_count` [`MirrorColumn`]s, one per
//! term of the query, in the order the terms were registered. All fields are
//! `u32` (LE) unless noted.
//!
//! | offset | field            | written by | meaning                                                           |
//! |--------|------------------|------------|-------------------------------------------------------------------|
//! | 0      | `capacity`       | GUEST      | rows every column has room for                                    |
//! | 4      | `handles_ptr`    | GUEST      | the handle column, `capacity` [`Handle`](crate::handles::Handle)s |
//! | 8      | `term_count`     | GUEST      | must equal the query's term count                                 |
//! | 12     | `busy`           | GUEST      | non-zero while the GUEST holds references into the columns        |
//! | 16     | `len`            | HOST       | rows in use, `..len` of every column is valid                     |
//! | 20     | `sync_code`      | HOST       | `i32`, 0 or the error of the last sync                            |
//! | 24     | `flags`          | HOST       | [`MIRROR_FLAG_RESYNCED`] if the last sync rewrote every row       |
//! | 28     | `added`          | HOST       | rows the last sync appended                                       |
//! | 32     | `removed`        | HOST       | rows the last sync removed                                        |
//! | 36     | `writeback_code` | HOST       | `i32`, 0, the error of the last writeback, or why its first bad row was rejected |
//! | 40     | `written`        | HOST       | dirty rows the last writeback applied, summed over Write columns  |
//! | 44     | `rejected`       | HOST       | dirty rows the last writeback rejected                            |
//! | 48     | `first_bad_row`  | HOST       | first rejected row, [`MIRROR_NO_ROW`] if none                     |
//! | 52     | columns          | GUEST      | `term_count` × [`MirrorColumn`]                                   |
//!
//! Each [`MirrorColumn`]:
//!
//! | offset | field       | meaning                                                                 |
//! |--------|-------------|-------------------------------------------------------------------------|
//! | 0      | `data_ptr`  | `capacity` components back to back, in the DIRECT byte layout          |
//! | 4      | `dirty_ptr` | Write terms only: the dirty bitset; ignored for Read and With terms    |
//!
//! The dirty bitset is `ceil(capacity / 64)` `u64` (LE) words. Row `r` is bit
//! `r % 64` of word `r / 64`.
//!
//! # Checks
//!
//! A sync or writeback fails with [`MIRROR_BAD_HEADER`], and touches nothing
//! else, unless:
//!
//! - the header and its columns lie in guest memory
//! - `term_count` matches the query
//! - the handle column, every data column and every Write term's bitset lie in
//!   guest memory at their full `capacity`, and none of them overlap each other
//!   or the header
//!
//! # Who owns which column
//!
//! Only Write columns are written back. Read and With columns, the handle
//! column and every HOST header field are the HOST's: edits to them are
//! ignored, and overwritten at the next sync that copies that row (the next
//! change, a moved row, or a resync). A dirty bit on a Read column's row is
//! never looked at.
//!
//! # With DIRECT
//!
//! A query can be bound in DIRECT mode and mirrored at once. If DIRECT `set`
//! and a MIRROR writeback both write the same component of the same row in a
//! stage, the writeback runs after the stage and wins.
//!
//! # Limits
//!
//! The HOST caps rows per mirror and mirror bytes per module. A sync that
//! would pass either fails with [`MIRROR_TOO_MANY_ROWS`] or
//! [`MIRROR_TOO_MANY_BYTES`] and leaves `len` at 0 until a later sync fits;
//! the GUEST's reserve export is not called. Neither is ever a trap.

use crate::ecs::components::{
    body, camera, collider, color, force, light, mesh, transform, velocity,
};

/// The fixed part of a mirror's header. See the module docs for the table.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct MirrorHeader {
    /// GUEST: rows every column has room for
    pub capacity: u32,
    /// GUEST: the handle column, `capacity` handles
    pub handles_ptr: u32,
    /// GUEST: must equal the query's term count
    pub term_count: u32,
    /// GUEST: non-zero while the GUEST holds references into the columns
    pub busy: u32,
    /// HOST: rows in use; `..len` of every column is valid
    pub len: u32,
    /// HOST: 0, or the error of the last sync
    pub sync_code: i32,
    /// HOST: [`MIRROR_FLAG_RESYNCED`] if the last sync rewrote every row
    pub flags: u32,
    /// HOST: rows the last sync appended
    pub added: u32,
    /// HOST: rows the last sync removed
    pub removed: u32,
    /// HOST: 0, the error of the last writeback, or why its first bad row was
    /// rejected
    pub writeback_code: i32,
    /// HOST: dirty rows the last writeback applied, summed over Write columns
    pub written: u32,
    /// HOST: dirty rows the last writeback rejected
    pub rejected: u32,
    /// HOST: the first rejected row, [`MIRROR_NO_ROW`] if none
    pub first_bad_row: u32,
}

/// Byte length of [`MirrorHeader`]; the columns start here.
pub const MIRROR_HEADER_LEN: usize = core::mem::size_of::<MirrorHeader>();

const _: () = assert!(MIRROR_HEADER_LEN == 52);

/// One term's column. See the module docs.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct MirrorColumn {
    /// `capacity` components back to back, in the DIRECT byte layout
    pub data_ptr: u32,
    /// Write terms only: the dirty bitset; ignored for Read and With terms
    pub dirty_ptr: u32,
}

/// Byte length of [`MirrorColumn`].
pub const MIRROR_COLUMN_LEN: usize = core::mem::size_of::<MirrorColumn>();

const _: () = assert!(MIRROR_COLUMN_LEN == 8);

/// Byte offset of each HOST field, for writing it alone.
pub const MIRROR_LEN_OFFSET: usize = core::mem::offset_of!(MirrorHeader, len);
/// byte offset of [`MirrorHeader::sync_code`]
pub const MIRROR_SYNC_CODE_OFFSET: usize = core::mem::offset_of!(MirrorHeader, sync_code);
/// byte offset of [`MirrorHeader::writeback_code`]
pub const MIRROR_WRITEBACK_CODE_OFFSET: usize = core::mem::offset_of!(MirrorHeader, writeback_code);

/// Header length for a query of `terms` terms.
#[must_use]
pub const fn mirror_header_len(terms: usize) -> usize {
    MIRROR_HEADER_LEN + terms * MIRROR_COLUMN_LEN
}

/// Words in the dirty bitset of a `capacity` row column.
#[must_use]
pub const fn dirty_words(capacity: usize) -> usize {
    capacity.div_ceil(64)
}

/// `flags`: the last sync rewrote every row, e.g. the first sync, after the
/// header changed or was resized, or when the HOST lost track of changes.
pub const MIRROR_FLAG_RESYNCED: u32 = 1;

/// `first_bad_row` when no row was rejected.
pub const MIRROR_NO_ROW: u32 = u32::MAX;

/// The header, a column or a bitset is out of bounds, overlaps another, or
/// `term_count` doesn't match the query.
pub const MIRROR_BAD_HEADER: i32 = -17;
/// The mirror would need more rows than the HOST allows per mirror.
pub const MIRROR_TOO_MANY_ROWS: i32 = -18;
/// The module's mirrors would need more bytes than the HOST allows.
pub const MIRROR_TOO_MANY_BYTES: i32 = -19;
/// The reserve export is missing, returned an error, or left `capacity` too
/// small.
pub const MIRROR_RESERVE_FAILED: i32 = -20;
/// `busy` was set during a `flush_commands`, so the mirror was skipped.
pub const MIRROR_BUSY: i32 = -21;
/// The query isn't mirrored.
pub const MIRROR_NOT_REGISTERED: i32 = -22;

/// Byte length of component `id` in the DIRECT and MIRROR layout, or `None`
/// for an id this ABI doesn't define.
#[must_use]
pub const fn component_size(id: u32) -> Option<usize> {
    use core::mem::size_of;
    match id {
        transform::TRANSFORM_COMPONENT_ID => Some(size_of::<transform::Transform>()),
        mesh::MESH_COMPONENT_ID => Some(size_of::<mesh::Mesh>()),
        color::COLOR_COMPONENT_ID => Some(size_of::<color::Color>()),
        camera::CAMERA_COMPONENT_ID => Some(size_of::<camera::Camera>()),
        light::DIRECTIONAL_LIGHT_COMPONENT_ID => Some(size_of::<light::DirectionalLight>()),
        body::RIGID_BODY_COMPONENT_ID => Some(size_of::<body::RigidBody>()),
        collider::COLLIDER_COMPONENT_ID => Some(size_of::<collider::Collider>()),
        velocity::VELOCITY_COMPONENT_ID => Some(size_of::<velocity::Velocity>()),
        force::EXTERNAL_FORCE_COMPONENT_ID => Some(size_of::<force::ExternalForce>()),
        force::EXTERNAL_IMPULSE_COMPONENT_ID => Some(size_of::<force::ExternalImpulse>()),
        _ => None,
    }
}
