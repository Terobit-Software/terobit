//! Host side of DIRECT queries (see `terobit_v1_abi::ecs::direct`).
//!
//! Each module has a [`QueryRegistry`]: the term lists it registered, and at
//! most one view per query. A view is the list of `(handle, entity)` rows that
//! matched when it was bound, taken from the module's own [`HandleTable`], so
//! a query never sees an entity the module doesn't own. Views are cleared when
//! a stage returns and when a command buffer is applied (see
//! [`QueryRegistry::clear_views`]).
//!
//! Every function here checks its arguments against untrusted guest values
//! and returns a [`DirectError`] instead of panicking; [`code`] turns the
//! result into the `i32` the guest sees. Each row is checked again on access,
//! so a row whose entity went away since the bind is reported, never touched.

use std::ops::Range;

use bevy::{
    camera::Projection,
    ecs::{
        entity::Entity,
        query::QueryBuilder,
        world::{EntityRef, World},
    },
};
use snafu::{ensure, OptionExt, ResultExt, Snafu};
use terobit_v1_abi::{
    ecs::direct::{
        QueryTerm, ACCESS_READ, ACCESS_WITH, ACCESS_WRITE, DIRECT_BAD_COMPONENT, DIRECT_BAD_LENGTH,
        DIRECT_BAD_TERM, DIRECT_CONFLICTING_ACCESS, DIRECT_DUPLICATE_COMPONENT,
        DIRECT_NOT_IN_QUERY, DIRECT_NOT_WRITABLE, DIRECT_OUT_OF_BOUNDS, DIRECT_RANGE_TOO_LARGE,
        DIRECT_ROW_GONE, DIRECT_ROW_OUT_OF_RANGE, DIRECT_STALE_VIEW, DIRECT_TOO_MANY_QUERIES,
        DIRECT_UNAVAILABLE, DIRECT_UNKNOWN_COMPONENT, DIRECT_UNKNOWN_QUERY, MAX_MODULE_QUERIES,
        MAX_QUERY_TERMS, MAX_RANGE_ROWS, QUERY_TERM_LEN,
    },
    handles::Handle,
};

use crate::{
    commands::util::decode_components::{decode_component, ComponentKind, DecodeComponentsError},
    handles::{HandleTable, SlotState},
    owned::{ModuleId, ModuleOwned},
};

/// A DIRECT call that can't be done. Each maps to one `DIRECT_*` code.
#[derive(Debug, Snafu)]
pub enum DirectError {
    /// guest range `ptr`+`len` is out of guest memory bounds (`memory_len`
    /// bytes)
    #[snafu(display(
        "guest range {ptr}+{len} is out of guest memory bounds ({memory_len} bytes)"
    ))]
    OutOfBounds {
        /// the guest pointer involved
        ptr: u32,
        /// length in bytes
        len: usize,
        /// the guest memory's length in bytes
        memory_len: usize,
    },

    /// length `len` is negative
    #[snafu(display("length {len} is negative"))]
    NegativeLength {
        /// length in bytes
        len: i32,
    },

    /// expected `expected` bytes, got `got`
    #[snafu(display("expected {expected} bytes, got {got}"))]
    WrongLength {
        /// what was expected
        expected: usize,
        /// what was given
        got: usize,
    },

    /// term list is `len` bytes, not a whole number of `QUERY_TERM_LEN` byte
    /// terms
    #[snafu(display(
        "term list is {len} bytes, not a whole number of {QUERY_TERM_LEN} byte terms"
    ))]
    TornTerms {
        /// length in bytes
        len: usize,
    },

    /// query has `count` terms, the max is `MAX_QUERY_TERMS`
    #[snafu(display("query has {count} terms, the max is {MAX_QUERY_TERMS}"))]
    TooManyTerms {
        /// the count given
        count: usize,
    },

    /// term `index` has unknown access `access`
    #[snafu(display("term {index} has unknown access {access}"))]
    BadTerm {
        /// the index involved
        index: usize,
        /// the access asked for
        access: u32,
    },

    /// unknown component id `id`
    #[snafu(display("unknown component id {id}"))]
    UnknownComponent {
        /// the id involved
        id: u32,
    },

    /// query names component `id` more than once
    #[snafu(display("query names component {id} more than once"))]
    DuplicateComponent {
        /// the id involved
        id: u32,
    },

    /// query asks for Read and Write of component `id`
    #[snafu(display("query asks for Read and Write of component {id}"))]
    ConflictingAccess {
        /// the id involved
        id: u32,
    },

    /// module already registered the max of `MAX_MODULE_QUERIES` queries
    #[snafu(display("module already registered the max of {MAX_MODULE_QUERIES} queries"))]
    TooManyQueries,

    /// no query has id `query`
    #[snafu(display("no query has id {query}"))]
    UnknownQuery {
        /// the query involved
        query: i32,
    },

    /// view `view` isn't bound in this stage
    #[snafu(display("view {view} isn't bound in this stage"))]
    StaleView {
        /// the view given
        view: i32,
    },

    /// rows `first`+`count` run past the view's `rows` rows
    #[snafu(display("rows {first}+{count} run past the view's {rows} rows"))]
    RowOutOfRange {
        /// the first row asked for
        first: i32,
        /// the count given
        count: i32,
        /// number of rows
        rows: usize,
    },

    /// query didn't declare Read or Write of component `id`
    #[snafu(display("query didn't declare Read or Write of component {id}"))]
    NotInQuery {
        /// the id involved
        id: u32,
    },

    /// query declared component `id` Read, not Write
    #[snafu(display("query declared component {id} Read, not Write"))]
    NotWritable {
        /// the id involved
        id: u32,
    },

    /// set data for component `id` is invalid
    #[snafu(display("set data for component {id} is invalid"))]
    BadComponent {
        /// the id involved
        id: u32,
        /// the error underneath
        source: DecodeComponentsError,
    },

    /// the entity of row `row`, or its component, is gone since the bind
    #[snafu(display("the entity of row {row}, or its component, is gone since the bind"))]
    RowGone {
        /// the row involved
        row: usize,
    },

    /// range of `count` rows is past the max of `MAX_RANGE_ROWS`
    #[snafu(display("range of {count} rows is past the max of {MAX_RANGE_ROWS}"))]
    RangeTooLarge {
        /// the count given
        count: i32,
    },

    /// the world isn't reachable outside a module call
    #[snafu(display("the world isn't reachable outside a module call"))]
    Unavailable,
}

impl DirectError {
    /// The `DIRECT_*` code the guest sees.
    #[must_use]
    pub const fn code(&self) -> i32 {
        match self {
            Self::OutOfBounds { .. } => DIRECT_OUT_OF_BOUNDS,
            Self::NegativeLength { .. }
            | Self::WrongLength { .. }
            | Self::TornTerms { .. }
            | Self::TooManyTerms { .. } => DIRECT_BAD_LENGTH,
            Self::BadTerm { .. } => DIRECT_BAD_TERM,
            Self::UnknownComponent { .. } => DIRECT_UNKNOWN_COMPONENT,
            Self::DuplicateComponent { .. } => DIRECT_DUPLICATE_COMPONENT,
            Self::ConflictingAccess { .. } => DIRECT_CONFLICTING_ACCESS,
            Self::TooManyQueries => DIRECT_TOO_MANY_QUERIES,
            Self::UnknownQuery { .. } => DIRECT_UNKNOWN_QUERY,
            Self::StaleView { .. } => DIRECT_STALE_VIEW,
            Self::RowOutOfRange { .. } => DIRECT_ROW_OUT_OF_RANGE,
            Self::NotInQuery { .. } => DIRECT_NOT_IN_QUERY,
            Self::NotWritable { .. } => DIRECT_NOT_WRITABLE,
            Self::BadComponent { .. } => DIRECT_BAD_COMPONENT,
            Self::RowGone { .. } => DIRECT_ROW_GONE,
            Self::RangeTooLarge { .. } => DIRECT_RANGE_TOO_LARGE,
            Self::Unavailable => DIRECT_UNAVAILABLE,
        }
    }
}

/// Turns a call's result into the `i32` the guest sees. Errors are logged at
/// debug: a module can make them every frame, and it gets the code anyway.
pub fn code(call: &'static str, result: Result<i32, DirectError>) -> i32 {
    match result {
        Ok(v) => v,
        Err(e) => {
            tracing::debug!(
                "Guest `{call}` failed with {}: {}",
                e.code(),
                snafu::Report::from_error(&e)
            );
            e.code()
        }
    }
}

/// What a query needs from one component.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// the entity must have it; it can't be read or written
    With,
    /// the entity must have it; it can be read
    Read,
    /// the entity must have it; it can be read and written
    Write,
}

/// A registered query: its raw terms (to find it again) and decoded ones.
#[derive(Debug)]
struct Query {
    raw: Vec<QueryTerm>,
    terms: Vec<(Access, ComponentKind)>,
}

impl Query {
    /// The component `id` names, if this query may read it (and write it, if
    /// `write`).
    fn access(&self, id: i32, write: bool) -> Result<ComponentKind, DirectError> {
        let id = id.cast_unsigned();
        let kind = ComponentKind::from_id(id)
            .ok()
            .context(UnknownComponentSnafu { id })?;
        let access = self
            .terms
            .iter()
            .find(|(_, k)| *k == kind)
            .map(|(access, _)| *access);
        match access {
            Some(Access::Write) => Ok(kind),
            Some(Access::Read) if !write => Ok(kind),
            Some(Access::Read) => NotWritableSnafu { id }.fail(),
            Some(Access::With) | None => NotInQuerySnafu { id }.fail(),
        }
    }
}

/// The rows a query matched when it was bound, in ascending slot order.
#[derive(Debug)]
struct View {
    rows: Vec<(Handle, Entity)>,
}

impl View {
    fn row(&self, row: i32) -> Result<(usize, Handle, Entity), DirectError> {
        let rows = self.rows.len();
        let index = usize::try_from(row).ok();
        let found = index.and_then(|i| self.rows.get(i).map(|(h, e)| (i, *h, *e)));
        found.context(RowOutOfRangeSnafu {
            first: row,
            count: 1,
            rows,
        })
    }

    /// Rows `first..first + count`, after checking the count cap.
    fn range(&self, first: i32, count: i32) -> Result<Range<usize>, DirectError> {
        let rows = self.rows.len();
        let n = usize::try_from(count)
            .ok()
            .context(RowOutOfRangeSnafu { first, count, rows })?;
        ensure!(n <= MAX_RANGE_ROWS, RangeTooLargeSnafu { count });
        let start =
            usize::try_from(first)
                .ok()
                .context(RowOutOfRangeSnafu { first, count, rows })?;
        let end = start
            .checked_add(n)
            .filter(|end| *end <= rows)
            .context(RowOutOfRangeSnafu { first, count, rows })?;
        Ok(start..end)
    }
}

/// One module's registered queries and the views bound this stage. A view's
/// id is its query's id.
#[derive(Debug, Default)]
pub struct QueryRegistry {
    queries: Vec<Query>,
    views: Vec<Option<View>>,
}

impl QueryRegistry {
    /// Number of registered queries.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.queries.len()
    }

    /// whether no queries are registered
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.queries.is_empty()
    }

    /// Drops every bound view. Called when a stage returns and whenever a
    /// command buffer is applied, since either may change the world.
    pub fn clear_views(&mut self) {
        for view in &mut self.views {
            *view = None;
        }
    }

    /// Whether any view is bound.
    pub fn has_views(&self) -> bool {
        self.views.iter().any(Option::is_some)
    }

    /// The decoded terms of registered query `query`, in registration order.
    #[must_use]
    pub fn terms(&self, query: u32) -> Option<&[(Access, ComponentKind)]> {
        self.queries.get(query as usize).map(|q| q.terms.as_slice())
    }

    fn query(&self, query: i32) -> Result<&Query, DirectError> {
        usize::try_from(query)
            .ok()
            .and_then(|q| self.queries.get(q))
            .context(UnknownQuerySnafu { query })
    }

    fn view(&self, view: i32) -> Result<(&Query, &View), DirectError> {
        let query = self.query(view)?;
        let bound = usize::try_from(view)
            .ok()
            .and_then(|v| self.views.get(v))
            .and_then(Option::as_ref)
            .context(StaleViewSnafu { view })?;
        Ok((query, bound))
    }

    /// Registers the term list in `bytes`, or finds the same list registered
    /// before. Returns its id.
    ///
    /// # Errors
    ///
    /// Returns a [`DirectError`] saying what failed.
    pub fn register(&mut self, bytes: &[u8]) -> Result<u32, DirectError> {
        ensure!(
            bytes.len().is_multiple_of(QUERY_TERM_LEN),
            TornTermsSnafu { len: bytes.len() }
        );
        let count = bytes.len() / QUERY_TERM_LEN;
        ensure!(count <= MAX_QUERY_TERMS, TooManyTermsSnafu { count });

        let raw: Vec<QueryTerm> = bytes
            .as_chunks::<QUERY_TERM_LEN>()
            .0
            .iter()
            .map(|chunk| bytemuck::pod_read_unaligned(chunk.as_slice()))
            .collect();
        if let Some(id) = self.queries.iter().position(|q| q.raw == raw) {
            return Ok(crate::abi::u32_of(id));
        }

        let mut terms: Vec<(Access, ComponentKind)> = Vec::with_capacity(count);
        for (index, term) in raw.iter().enumerate() {
            let access = match term.access {
                ACCESS_WITH => Access::With,
                ACCESS_READ => Access::Read,
                ACCESS_WRITE => Access::Write,
                access => return BadTermSnafu { index, access }.fail(),
            };
            let id = term.component;
            let kind = ComponentKind::from_id(id)
                .ok()
                .context(UnknownComponentSnafu { id })?;
            if let Some((seen, _)) = terms.iter().find(|(_, k)| *k == kind) {
                let conflict = matches!(
                    (seen, access),
                    (Access::Read, Access::Write) | (Access::Write, Access::Read)
                );
                ensure!(!conflict, ConflictingAccessSnafu { id });
                return DuplicateComponentSnafu { id }.fail();
            }
            terms.push((access, kind));
        }

        ensure!(self.queries.len() < MAX_MODULE_QUERIES, TooManyQueriesSnafu);
        self.queries.push(Query { raw, terms });
        self.views.push(None);
        Ok(crate::abi::u32_of(self.queries.len() - 1))
    }

    /// Binds `query`'s view to the module's entities that match it now,
    /// replacing an earlier view of it. Returns the row count.
    ///
    /// One pass over the archetypes that have the marker and every term's
    /// components, instead of a lookup per handle; rows still come out in
    /// slot order.
    ///
    /// # Errors
    ///
    /// Returns a [`DirectError`] saying what failed.
    pub fn bind(
        &mut self,
        world: &mut World,
        module: ModuleId,
        table: &HandleTable,
        query: i32,
    ) -> Result<u32, DirectError> {
        let terms: Vec<ComponentKind> = self.query(query)?.terms.iter().map(|(_, k)| *k).collect();
        let rows = matching_rows(world, module, table, &terms);
        let count = crate::abi::u32_of(rows.len());
        if let Some(view) = usize::try_from(query)
            .ok()
            .and_then(|q| self.views.get_mut(q))
        {
            *view = Some(View { rows });
        }
        Ok(count)
    }
}

/// The module's bound entities that have every kind in `terms`, in slot
/// order.
pub(crate) fn matching_rows(
    world: &mut World,
    module: ModuleId,
    table: &HandleTable,
    terms: &[ComponentKind],
) -> Vec<(Handle, Entity)> {
    let mut ids = Vec::new();
    for kind in terms {
        for id in kind.bevy_components(world) {
            match id {
                Some(id) => ids.push(id),
                // never registered, so no entity has it
                None => return Vec::new(),
            }
        }
    }
    let check_projection = terms.contains(&ComponentKind::Camera);

    let mut builder = QueryBuilder::<(Entity, &ModuleOwned)>::new(world);
    for id in ids {
        builder.with_id(id);
    }
    let mut state = builder.build();

    // mark matching slots, then read them back in slot order
    let mut matched = vec![0u64; table.slot_count().div_ceil(64)];
    let mut count = 0;
    for (entity, owned) in state.iter(world) {
        if owned.module != module || table.state(owned.handle) != Some(SlotState::Bound(entity)) {
            continue;
        }
        if check_projection
            && !matches!(
                world.get::<Projection>(entity),
                Some(Projection::Perspective(_))
            )
        {
            continue;
        }
        let slot = owned.handle.slot as usize;
        if let Some(word) = matched.get_mut(slot / 64) {
            *word |= 1 << (slot % 64);
            count += 1;
        }
    }
    let mut rows = Vec::with_capacity(count);
    rows.extend(table.bound_slots().filter(|(handle, _)| {
        let slot = handle.slot as usize;
        matched
            .get(slot / 64)
            .is_some_and(|w| w & (1 << (slot % 64)) != 0)
    }));
    rows
}

/// The row's entity, if it is still bound to the row's handle and exists.
fn live<'w>(
    world: &'w World,
    table: &HandleTable,
    row: usize,
    handle: Handle,
    entity: Entity,
) -> Result<EntityRef<'w>, DirectError> {
    ensure!(
        table.state(handle) == Some(SlotState::Bound(entity)),
        RowGoneSnafu { row }
    );
    world.get_entity(entity).ok().context(RowGoneSnafu { row })
}

/// `ptr..ptr + len` in guest memory.
fn guest_range(memory_len: usize, ptr: i32, len: usize) -> Result<Range<usize>, DirectError> {
    let start = ptr.cast_unsigned() as usize;
    let end = start
        .checked_add(len)
        .filter(|end| *end <= memory_len)
        .context(OutOfBoundsSnafu {
            ptr: ptr.cast_unsigned(),
            len,
            memory_len,
        })?;
    Ok(start..end)
}

/// A guest length that must be exactly `expected`.
fn exact_len(len: i32, expected: usize) -> Result<usize, DirectError> {
    let got = usize::try_from(len)
        .ok()
        .context(NegativeLengthSnafu { len })?;
    ensure!(got == expected, WrongLengthSnafu { expected, got });
    Ok(got)
}

/// `query_register`: reads the term list at `ptr..ptr + len` and registers it.
///
/// # Errors
///
/// Returns a [`DirectError`] saying what failed.
pub fn register(
    registry: &mut QueryRegistry,
    memory: &[u8],
    ptr: i32,
    len: i32,
) -> Result<i32, DirectError> {
    let len = usize::try_from(len)
        .ok()
        .context(NegativeLengthSnafu { len })?;
    let max = MAX_QUERY_TERMS * QUERY_TERM_LEN;
    ensure!(
        len <= max,
        TooManyTermsSnafu {
            count: len / QUERY_TERM_LEN
        }
    );
    let range = guest_range(memory.len(), ptr, len)?;
    let bytes = memory.get(range).context(OutOfBoundsSnafu {
        ptr: ptr.cast_unsigned(),
        len,
        memory_len: memory.len(),
    })?;
    registry.register(bytes).map(u32::cast_signed)
}

/// `view_bind`: binds `query` and returns its row count.
///
/// # Errors
///
/// Returns a [`DirectError`] saying what failed.
pub fn bind(
    registry: &mut QueryRegistry,
    world: &mut World,
    module: ModuleId,
    table: &HandleTable,
    query: i32,
) -> Result<i32, DirectError> {
    registry
        .bind(world, module, table, query)
        .map(u32::cast_signed)
}

/// `row_handle`: writes one row's handle at `out_ptr`.
///
/// # Errors
///
/// Returns a [`DirectError`] saying what failed.
pub fn row_handle(
    registry: &QueryRegistry,
    memory: &mut [u8],
    view: i32,
    row: i32,
    out_ptr: i32,
) -> Result<i32, DirectError> {
    let (_, bound) = registry.view(view)?;
    let (_, handle, _) = bound.row(row)?;
    write_guest(memory, out_ptr, &handle.to_le_bytes())?;
    Ok(0)
}

/// `get`: copies one component of one row to `out_ptr`.
///
/// # Errors
///
/// Returns a [`DirectError`] saying what failed.
#[allow(clippy::too_many_arguments)]
pub fn get(
    registry: &QueryRegistry,
    world: &World,
    table: &HandleTable,
    memory: &mut [u8],
    view: i32,
    row: i32,
    component: i32,
    out_ptr: i32,
    out_len: i32,
) -> Result<i32, DirectError> {
    get_range(
        registry, world, table, memory, view, component, row, 1, out_ptr, out_len,
    )
}

/// `get_range`: copies one component of rows `first..first + count` to
/// `out_ptr`, back to back. Writes nothing unless every row can be read.
///
/// # Errors
///
/// Returns a [`DirectError`] saying what failed.
#[allow(clippy::too_many_arguments)]
pub fn get_range(
    registry: &QueryRegistry,
    world: &World,
    table: &HandleTable,
    memory: &mut [u8],
    view: i32,
    component: i32,
    first: i32,
    count: i32,
    out_ptr: i32,
    out_len: i32,
) -> Result<i32, DirectError> {
    let (query, bound) = registry.view(view)?;
    let kind = query.access(component, false)?;
    let rows = bound.range(first, count)?;
    let len = exact_len(out_len, rows.len() * kind.size())?;
    let dst = guest_range(memory.len(), out_ptr, len)?;

    let mut out = Vec::with_capacity(len);
    // `bound.range` checked `rows` against the bound rows
    let bound_rows = bound.rows.get(rows.clone()).unwrap_or_default();
    for (row, (handle, entity)) in bound_rows.iter().enumerate() {
        let row = rows.start + row;
        let entity = live(world, table, row, *handle, *entity)?;
        ensure!(kind.encode(entity, &mut out), RowGoneSnafu { row });
    }
    write_guest_range(memory, dst, &out)?;
    Ok(0)
}

/// `set`: replaces one component of one row with the bytes at `in_ptr`.
///
/// # Errors
///
/// Returns a [`DirectError`] saying what failed.
#[allow(clippy::too_many_arguments)]
pub fn set(
    registry: &QueryRegistry,
    world: &mut World,
    table: &HandleTable,
    memory: &[u8],
    view: i32,
    row: i32,
    component: i32,
    in_ptr: i32,
    in_len: i32,
) -> Result<i32, DirectError> {
    set_range(
        registry, world, table, memory, view, component, row, 1, in_ptr, in_len,
    )
}

/// `set_range`: replaces one component of rows `first..first + count` with
/// the values at `in_ptr`, back to back. Checks every value and row before
/// writing any.
///
/// # Errors
///
/// Returns a [`DirectError`] saying what failed.
#[allow(clippy::too_many_arguments)]
pub fn set_range(
    registry: &QueryRegistry,
    world: &mut World,
    table: &HandleTable,
    memory: &[u8],
    view: i32,
    component: i32,
    first: i32,
    count: i32,
    in_ptr: i32,
    in_len: i32,
) -> Result<i32, DirectError> {
    let (query, bound) = registry.view(view)?;
    let kind = query.access(component, true)?;
    let rows = bound.range(first, count)?;
    let size = kind.size();
    let len = exact_len(in_len, rows.len() * size)?;
    let src = guest_range(memory.len(), in_ptr, len)?;
    let bytes = memory.get(src).context(OutOfBoundsSnafu {
        ptr: in_ptr.cast_unsigned(),
        len,
        memory_len: memory.len(),
    })?;

    let id = kind.id();
    let mut writes = Vec::with_capacity(rows.len());
    // `bound.range` checked `rows` against the bound rows
    let bound_rows = bound.rows.get(rows.clone()).unwrap_or_default();
    for ((row, (handle, entity)), data) in
        bound_rows.iter().enumerate().zip(bytes.chunks_exact(size))
    {
        let row = rows.start + row;
        let value = decode_component(id, data).context(BadComponentSnafu { id })?;
        let target = live(world, table, row, *handle, *entity)?;
        ensure!(kind.is_on(target), RowGoneSnafu { row });
        writes.push((row, *entity, value));
    }

    for (row, entity, value) in writes {
        let mut target = world
            .get_entity_mut(entity)
            .ok()
            .context(RowGoneSnafu { row })?;
        ensure!(value.write(&mut target), RowGoneSnafu { row });
    }
    Ok(0)
}

fn write_guest(memory: &mut [u8], ptr: i32, bytes: &[u8]) -> Result<(), DirectError> {
    let dst = guest_range(memory.len(), ptr, bytes.len())?;
    write_guest_range(memory, dst, bytes)
}

fn write_guest_range(
    memory: &mut [u8],
    dst: Range<usize>,
    bytes: &[u8],
) -> Result<(), DirectError> {
    let memory_len = memory.len();
    let (ptr, len) = (crate::abi::u32_of(dst.start), dst.len());
    let target = memory.get_mut(dst).context(OutOfBoundsSnafu {
        ptr,
        len,
        memory_len,
    })?;
    ensure!(
        target.len() == bytes.len(),
        WrongLengthSnafu {
            expected: target.len(),
            got: bytes.len(),
        }
    );
    target.copy_from_slice(bytes);
    Ok(())
}
