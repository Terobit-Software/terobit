//! Host side of MIRROR queries (see `terobit_v1_abi::ecs::mirror`).
//!
//! A mirror is a registered DIRECT query (see [`crate::direct`]) plus a header
//! in guest memory. The host keeps its own list of the mirror's rows (handle
//! and entity) and an entity to row index; the guest's handle column is only
//! ever written, never trusted.
//!
//! - [`sync_mirrors`] runs before every stage and after every flush. It
//!   re-checks the entities in the module's structure [`journal`], appends new
//!   matches and swap-removes old ones, then copies the components that changed
//!   since the last sync. Change ticks come from Bevy: each column is one pass
//!   over the dense tick column of the matching archetypes, and only changed
//!   rows are looked up and copied
//! - [`writeback_mirrors`] runs after every stage and at the start of every
//!   flush. It walks each Write column's dirty bitset a 64 row word at a time,
//!   checks each dirty row exactly as DIRECT `set` does and writes it through
//!   Bevy's `Mut`
//!
//! Each writeback stamps its writes with a tick of its own and records it, so
//! the next sync can skip what the mirror itself wrote (no echo) while still
//! seeing every other change, DIRECT `set`s and other mirrors included.

use bevy::ecs::{
    change_detection::{DetectChanges, Tick},
    component::Component,
    entity::{Entity, EntityHashMap, EntityHashSet},
    query::With,
    world::{Ref, World},
};
use runtime_consts::sandbox::{MAX_MIRROR_ROWS, MAX_MODULE_MIRROR_BYTES};
use snafu::Snafu;
use terobit_v1_abi::{
    ecs::{
        direct::DIRECT_ROW_GONE,
        mirror::{
            dirty_words, MirrorHeader, MIRROR_BAD_HEADER, MIRROR_BUSY, MIRROR_FLAG_RESYNCED,
            MIRROR_HEADER_LEN, MIRROR_NO_ROW, MIRROR_RESERVE_FAILED, MIRROR_TOO_MANY_BYTES,
            MIRROR_TOO_MANY_ROWS,
        },
    },
    handles::{Handle, HANDLE_LEN},
};

use crate::{
    commands::util::decode_components::{
        decode_component, encode_body, encode_camera, encode_collider, encode_color, encode_force,
        encode_impulse, encode_light, encode_mesh, encode_transform, encode_velocity,
        ComponentKind,
    },
    direct::{matching_rows, Access, DirectError, QueryRegistry},
    handles::{HandleTable, SlotState},
    owned::{ModuleId, ModuleOwned},
    render::{ModuleColor, ModuleMesh},
};

pub mod journal;
pub mod layout;
#[doc(hidden)]
pub mod vec_guest;

use journal::{Journal, ModuleStructureLog};
use layout::{mirror_bytes, read_layout, span, Layout, LayoutError};

/// Why a sync or writeback of one mirror didn't happen. Each maps to the
/// `sync_code` or `writeback_code` the guest sees.
#[derive(Debug, Snafu)]
pub enum MirrorError {
    /// mirror header is invalid
    #[snafu(display("mirror header is invalid"))]
    BadHeader {
        /// the error underneath
        source: LayoutError,
    },

    /// mirror needs `rows` rows, the max is `max`
    #[snafu(display("mirror needs {rows} rows, the max is {max}"))]
    TooManyRows {
        /// number of rows
        rows: usize,
        /// the largest allowed
        max: u32,
    },

    /// module mirrors need `bytes` bytes, the max is `max`
    #[snafu(display("module mirrors need {bytes} bytes, the max is {max}"))]
    TooManyBytes {
        /// size in bytes
        bytes: u64,
        /// the largest allowed
        max: u64,
    },

    /// guest has no mirror reserve export
    #[snafu(display("guest has no mirror reserve export"))]
    ReserveMissing,

    /// guest mirror reserve export returned `code`
    #[snafu(display("guest mirror reserve export returned {code}"))]
    ReserveRefused {
        /// the status code
        code: i32,
    },

    /// after reserving, capacity is `capacity` but `rows` rows are needed
    #[snafu(display("after reserving, capacity is {capacity} but {rows} rows are needed"))]
    CapacityTooSmall {
        /// the capacity available
        capacity: u32,
        /// number of rows
        rows: usize,
    },

    /// mirror is busy during a flush
    #[snafu(display("mirror is busy during a flush"))]
    Busy,
}

impl MirrorError {
    /// the `MIRROR_*` status code the guest sees for this error
    #[must_use]
    pub const fn code(&self) -> i32 {
        match self {
            Self::BadHeader { .. } => MIRROR_BAD_HEADER,
            Self::TooManyRows { .. } => MIRROR_TOO_MANY_ROWS,
            Self::TooManyBytes { .. } => MIRROR_TOO_MANY_BYTES,
            Self::ReserveMissing | Self::ReserveRefused { .. } | Self::CapacityTooSmall { .. } => {
                MIRROR_RESERVE_FAILED
            }
            Self::Busy => MIRROR_BUSY,
        }
    }
}

/// The guest's reserve export trapped; the module must be poisoned.
#[derive(Debug, Snafu)]
#[snafu(display("guest mirror reserve export trapped for query {query}"))]
pub struct ReserveTrapped {
    /// the query whose mirror was being grown
    pub query: u32,
    /// the trap
    pub source: wasmtime::Error,
}

/// What [`MirrorGuest::reserve`] can fail with besides a refusal.
#[derive(Debug)]
pub enum ReserveError {
    /// The guest doesn't export it.
    Missing,
    /// It trapped.
    Trapped(wasmtime::Error),
}

/// The guest side a sync needs: its memory, and a way to ask it to grow a
/// mirror. Memory may move when the guest grows, so it is fetched again after
/// every reserve.
pub trait MirrorGuest {
    /// the guest's linear memory as it is now
    fn memory(&mut self) -> &mut [u8];
    /// Calls the reserve export: `Ok` with its return value.
    ///
    /// # Errors
    ///
    /// Returns a [`ReserveError`] saying what failed.
    fn reserve(&mut self, query: u32, rows: u32) -> Result<i32, ReserveError>;
}

/// What the last sync of a mirror did, for tests and benches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SyncStats {
    /// Every row was rewritten.
    pub full: bool,
    /// Rows appended and removed.
    pub added: u32,
    /// rows the sync removed
    pub removed: u32,
    /// Component values copied into the guest, summed over columns.
    pub copied: u32,
}

/// One mirrored query.
#[derive(Debug)]
pub struct Mirror {
    query: u32,
    header_ptr: u32,
    rows: Vec<(Handle, Entity)>,
    index: EntityHashMap<u32>,
    /// Tick of the last sync; changes after it are copied by the next.
    synced: Option<Tick>,
    /// Tick this mirror's last writeback stamped its writes with.
    echo: Option<Tick>,
    /// The header as checked at the last good sync.
    layout: Option<Layout>,
    /// The guest's columns may not match `rows`: rewrite every row next sync.
    resync: bool,
    /// Column bytes the last good sync needed, for the per-module cap.
    bytes: u64,
    stats: SyncStats,
}

impl Mirror {
    fn new(query: u32, header_ptr: u32) -> Self {
        Self {
            query,
            header_ptr,
            rows: Vec::new(),
            index: EntityHashMap::default(),
            synced: None,
            echo: None,
            layout: None,
            resync: true,
            bytes: 0,
            stats: SyncStats::default(),
        }
    }

    /// the query this mirrors
    #[must_use]
    pub const fn query(&self) -> u32 {
        self.query
    }

    /// where the mirror's header is in guest memory
    #[must_use]
    pub const fn header_ptr(&self) -> u32 {
        self.header_ptr
    }

    /// The rows as the host has them, in the order the guest sees them.
    #[must_use]
    pub fn rows(&self) -> &[(Handle, Entity)] {
        &self.rows
    }

    /// what the last sync did
    #[must_use]
    pub const fn stats(&self) -> SyncStats {
        self.stats
    }
}

/// One module's mirrors.
#[derive(Debug)]
pub struct MirrorRegistry {
    mirrors: Vec<Mirror>,
    max_rows: u32,
    max_bytes: u64,
}

impl Default for MirrorRegistry {
    fn default() -> Self {
        Self::with_limits(MAX_MIRROR_ROWS, MAX_MODULE_MIRROR_BYTES)
    }
}

impl MirrorRegistry {
    /// A registry with custom caps, for tests and benches.
    #[must_use]
    pub const fn with_limits(max_rows: u32, max_bytes: u64) -> Self {
        Self {
            mirrors: Vec::new(),
            max_rows,
            max_bytes,
        }
    }

    /// how many mirrors are registered
    #[must_use]
    pub const fn len(&self) -> usize {
        self.mirrors.len()
    }

    /// whether no mirrors are registered
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.mirrors.is_empty()
    }

    /// the mirror of `query`, if it has one
    #[must_use]
    pub fn get(&self, query: u32) -> Option<&Mirror> {
        self.mirrors.iter().find(|m| m.query == query)
    }

    /// Mirrors `query` into the header at `header_ptr`, or moves an existing
    /// mirror there. Either way its next sync rewrites every row.
    pub fn register(&mut self, query: u32, header_ptr: u32) {
        match self.mirrors.iter_mut().find(|m| m.query == query) {
            Some(m) => {
                m.header_ptr = header_ptr;
                m.resync = true;
            }
            None => self.mirrors.push(Mirror::new(query, header_ptr)),
        }
    }
}

/// What a sync needs from the module that isn't in guest memory.
pub struct ModuleView<'a> {
    /// the module being synced
    pub module: ModuleId,
    /// the module's handle table
    pub table: &'a HandleTable,
    /// the module's registered queries
    pub queries: &'a QueryRegistry,
}

/// The handle of `entity`, if it is the module's, bound, and has every term.
fn member(
    world: &World,
    view: &ModuleView,
    terms: &[(Access, ComponentKind)],
    entity: Entity,
) -> Option<Handle> {
    let e = world.get_entity(entity).ok()?;
    let owned = e.get::<ModuleOwned>()?;
    let ok = owned.module == view.module
        && view.table.state(owned.handle) == Some(SlotState::Bound(entity))
        && terms.iter().all(|(_, kind)| kind.is_on(e));
    ok.then_some(owned.handle)
}

/// Syncs every mirror of a module, draining its structure journal.
///
/// `flush` skips mirrors the guest marked busy. Only a trap in the reserve
/// export is an error; everything else is reported in the mirror's header.
///
/// # Errors
///
/// Returns a [`ReserveTrapped`] saying what failed.
pub fn sync_mirrors(
    world: &mut World,
    view: &ModuleView,
    mirrors: &mut MirrorRegistry,
    guest: &mut dyn MirrorGuest,
    flush: bool,
) -> Result<(), ReserveTrapped> {
    let journal = world
        .get_resource_mut::<ModuleStructureLog>()
        .map_or_default(|mut log| log.take(view.module));
    for index in 0..mirrors.mirrors.len() {
        sync_at(world, view, mirrors, index, guest, &journal, flush)?;
    }
    Ok(())
}

/// Syncs the mirror of `query` alone, e.g. right after it's registered. The
/// journal is left for the next [`sync_mirrors`].
///
/// # Errors
///
/// Returns a [`ReserveTrapped`] saying what failed.
pub fn sync_mirror(
    world: &mut World,
    view: &ModuleView,
    mirrors: &mut MirrorRegistry,
    query: u32,
    guest: &mut dyn MirrorGuest,
) -> Result<Result<(), i32>, ReserveTrapped> {
    let Some(index) = mirrors.mirrors.iter().position(|m| m.query == query) else {
        return Ok(Ok(()));
    };
    let code = sync_at(
        world,
        view,
        mirrors,
        index,
        guest,
        &Journal::default(),
        false,
    )?;
    Ok(match code {
        0 => Ok(()),
        code => Err(code),
    })
}

/// Syncs `mirrors[index]` and writes its `sync_code`. Returns that code.
fn sync_at(
    world: &mut World,
    view: &ModuleView,
    mirrors: &mut MirrorRegistry,
    index: usize,
    guest: &mut dyn MirrorGuest,
    journal: &Journal,
    flush: bool,
) -> Result<i32, ReserveTrapped> {
    let (max_rows, max_bytes) = (mirrors.max_rows, mirrors.max_bytes);
    let others: u64 = mirrors
        .mirrors
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != index)
        .map(|(_, m)| m.bytes)
        .sum();
    let Some(m) = mirrors.mirrors.get_mut(index) else {
        return Ok(0);
    };
    let Some(terms) = view.queries.terms(m.query) else {
        return Ok(0);
    };

    let result = sync_one(
        world, view, m, terms, guest, journal, flush, max_rows, max_bytes, others, true,
    );
    let code = match result {
        Ok(()) => 0,
        Err(SyncFailure::Trap(e)) => return Err(e),
        Err(SyncFailure::Mirror(e)) => {
            tracing::debug!(
                "Mirror of query {} not synced: {}",
                m.query,
                snafu::Report::from_error(&e)
            );
            // whatever the guest holds no longer matches the host's rows
            m.resync = true;
            m.bytes = 0;
            m.stats = SyncStats::default();
            if !matches!(e, MirrorError::Busy) {
                put_u32(guest.memory(), m.header_ptr, field::LEN, 0);
            }
            e.code()
        }
    };
    put_u32(
        guest.memory(),
        m.header_ptr,
        field::SYNC_CODE,
        code.cast_unsigned(),
    );
    Ok(code)
}

enum SyncFailure {
    Mirror(MirrorError),
    Trap(ReserveTrapped),
}

impl From<MirrorError> for SyncFailure {
    fn from(e: MirrorError) -> Self {
        Self::Mirror(e)
    }
}

fn layout_of(
    guest: &mut dyn MirrorGuest,
    m: &Mirror,
    terms: &[(Access, ComponentKind)],
) -> Result<Layout, MirrorError> {
    read_layout(guest.memory(), m.header_ptr, terms)
        .map_err(|source| MirrorError::BadHeader { source })
}

#[allow(clippy::too_many_arguments)]
#[allow(
    clippy::too_many_lines,
    reason = "one mirror sync: reserve, write rows, publish; the steps share guest state"
)]
fn sync_one(
    world: &mut World,
    view: &ModuleView,
    m: &mut Mirror,
    terms: &[(Access, ComponentKind)],
    guest: &mut dyn MirrorGuest,
    journal: &Journal,
    flush: bool,
    max_rows: u32,
    max_bytes: u64,
    others: u64,
    retry: bool,
) -> Result<(), SyncFailure> {
    let mut layout = layout_of(guest, m, terms)?;
    if flush && layout.busy {
        return Err(MirrorError::Busy.into());
    }

    // structure first: which entities are rows, and where
    let mut full = m.synced.is_none() || m.resync || journal.overflowed;
    let mut fresh = Vec::new();
    let (mut added, mut removed) = (0, 0);
    if full {
        rebuild(world, view, m, terms);
    } else {
        (added, removed) = apply_journal(world, view, m, terms, &journal.entities, &mut fresh);
    }

    let rows = m.rows.len();
    if rows > max_rows as usize {
        return Err(MirrorError::TooManyRows {
            rows,
            max: max_rows,
        }
        .into());
    }
    let bytes = mirror_bytes(terms, crate::abi::u32_of(rows));
    if others.saturating_add(bytes) > max_bytes {
        return Err(MirrorError::TooManyBytes {
            bytes: others.saturating_add(bytes),
            max: max_bytes,
        }
        .into());
    }

    if (layout.capacity as usize) < rows {
        match guest.reserve(m.query, crate::abi::u32_of(rows)) {
            Ok(0) => {}
            Ok(code) => return Err(MirrorError::ReserveRefused { code }.into()),
            Err(ReserveError::Missing) => return Err(MirrorError::ReserveMissing.into()),
            Err(ReserveError::Trapped(source)) => {
                return Err(SyncFailure::Trap(ReserveTrapped {
                    query: m.query,
                    source,
                }));
            }
        }
        layout = layout_of(guest, m, terms)?;
        if (layout.capacity as usize) < rows {
            return Err(MirrorError::CapacityTooSmall {
                capacity: layout.capacity,
                rows,
            }
            .into());
        }
    }
    // moved or resized: what was copied before isn't where it was
    if !m.layout.as_ref().is_some_and(|old| old.same_place(&layout)) {
        full = true;
    }

    let now = world.read_change_tick();
    let mut copied = 0;
    let mut stale = Vec::new();
    {
        let memory = guest.memory();
        for column in &layout.columns {
            let pick = match (full, m.synced) {
                (false, Some(last)) => Pick::Changed {
                    last,
                    echo: m.echo,
                    now,
                },
                _ => Pick::All,
            };
            copied += copy_column(
                world,
                column.kind,
                column.data,
                pick,
                &m.index,
                memory,
                &mut stale,
            );
        }
        if full {
            for (row, (handle, _)) in m.rows.iter().enumerate() {
                put_handle(memory, layout.handles, row, *handle);
            }
        } else {
            fresh.sort_unstable();
            fresh.dedup();
            fresh.retain(|row| (*row as usize) < m.rows.len());
            let mut buf = Vec::new();
            for &row in &fresh {
                let Some(&(handle, entity)) = m.rows.get(row as usize) else {
                    continue;
                };
                put_handle(memory, layout.handles, row as usize, handle);
                let Ok(e) = world.get_entity(entity) else {
                    stale.push(entity);
                    continue;
                };
                for column in &layout.columns {
                    buf.clear();
                    if column.kind.encode(e, &mut buf) {
                        put_value(memory, column.data, row, &buf);
                        copied += 1;
                    } else {
                        stale.push(entity);
                    }
                }
            }
        }
        // nothing is dirty right after a sync
        for column in &layout.columns {
            if let Some(dirty) = column.dirty {
                let len = dirty_words(layout.capacity as usize) * 8;
                if let Some(bits) = span(memory.len(), dirty, len).and_then(|r| memory.get_mut(r)) {
                    bits.fill(0);
                }
            }
        }
    }

    if !stale.is_empty() && retry {
        // a member whose component can't be read any more (e.g. a camera
        // switched to an orthographic projection): resync, which drops it
        tracing::debug!(
            "{} rows of mirror {} stopped matching without a structure change, resyncing",
            stale.len(),
            m.query
        );
        m.resync = true;
        m.layout = Some(layout);
        m.synced = None;
        return sync_one(
            world, view, m, terms, guest, journal, flush, max_rows, max_bytes, others, false,
        );
    }

    let memory = guest.memory();
    let flags = if full { MIRROR_FLAG_RESYNCED } else { 0 };
    let (added, removed) = if full {
        (crate::abi::u32_of(m.rows.len()), 0)
    } else {
        (added, removed)
    };
    put_u32(
        memory,
        m.header_ptr,
        field::LEN,
        crate::abi::u32_of(m.rows.len()),
    );
    put_u32(memory, m.header_ptr, field::FLAGS, flags);
    put_u32(memory, m.header_ptr, field::ADDED, added);
    put_u32(memory, m.header_ptr, field::REMOVED, removed);

    m.layout = Some(layout);
    // a value that still couldn't be read after the retry: try again next time
    m.resync = !stale.is_empty();
    m.bytes = bytes;
    // changes from here on are newer than `synced`
    m.synced = Some(world.increment_change_tick());
    m.stats = SyncStats {
        full,
        added,
        removed,
        copied,
    };
    Ok(())
}

/// Rows from scratch: every bound handle of the module that matches, in slot
/// order.
fn rebuild(
    world: &mut World,
    view: &ModuleView,
    m: &mut Mirror,
    terms: &[(Access, ComponentKind)],
) {
    let kinds: Vec<ComponentKind> = terms.iter().map(|(_, k)| *k).collect();
    m.rows = matching_rows(world, view.module, view.table, &kinds);
    m.index.clear();
    for (row, (_, entity)) in m.rows.iter().enumerate() {
        m.index.insert(*entity, crate::abi::u32_of(row));
    }
}

/// Re-checks each journaled entity: appends new matches, swap-removes rows
/// that stopped matching. Rows that need a full copy go in `fresh`.
fn apply_journal(
    world: &World,
    view: &ModuleView,
    m: &mut Mirror,
    terms: &[(Access, ComponentKind)],
    entities: &[Entity],
    fresh: &mut Vec<u32>,
) -> (u32, u32) {
    let (mut added, mut removed) = (0, 0);
    let mut seen = EntityHashSet::default();
    for &entity in entities {
        if !seen.insert(entity) {
            continue;
        }
        let now = member(world, view, terms, entity);
        match (m.index.get(&entity).copied(), now) {
            (None, Some(handle)) => {
                let row = crate::abi::u32_of(m.rows.len());
                m.rows.push((handle, entity));
                m.index.insert(entity, row);
                fresh.push(row);
                added += 1;
            }
            (Some(row), None) => {
                m.index.remove(&entity);
                let last = m.rows.len().saturating_sub(1);
                m.rows.swap_remove(row as usize);
                if (row as usize) < last
                    && let Some(&(_, moved)) = m.rows.get(row as usize)
                {
                    m.index.insert(moved, row);
                    fresh.push(row);
                }
                removed += 1;
            }
            (Some(row), Some(handle)) => {
                if let Some(slot) = m.rows.get_mut(row as usize)
                    && slot.0 != handle
                {
                    slot.0 = handle;
                    fresh.push(row);
                }
            }
            (None, None) => {}
        }
    }
    (added, removed)
}

/// Which rows a column copy covers.
#[derive(Clone, Copy)]
enum Pick {
    All,
    /// Values changed after `last`, except those stamped `echo`.
    Changed {
        last: Tick,
        echo: Option<Tick>,
        now: Tick,
    },
}

impl Pick {
    fn wants(self, changed: Tick) -> bool {
        match self {
            Self::All => true,
            Self::Changed { last, echo, now } => {
                changed.is_newer_than(last, now) && Some(changed) != echo
            }
        }
    }
}

/// Copies one column's values for the rows in `index` that `pick` wants.
/// Members whose value can't be encoded go in `stale`. Returns values copied.
fn copy_column(
    world: &mut World,
    kind: ComponentKind,
    data: u32,
    pick: Pick,
    index: &EntityHashMap<u32>,
    memory: &mut [u8],
    stale: &mut Vec<Entity>,
) -> u32 {
    match kind {
        ComponentKind::Transform => scan(world, pick, index, memory, data, stale, |t| {
            Some(encode_transform(t))
        }),
        ComponentKind::Mesh => {
            scan::<ModuleMesh, _>(world, pick, index, memory, data, stale, |m| {
                Some(encode_mesh(m))
            })
        }
        ComponentKind::Color => {
            scan::<ModuleColor, _>(world, pick, index, memory, data, stale, |c| {
                Some(encode_color(c))
            })
        }
        ComponentKind::Camera => scan(world, pick, index, memory, data, stale, encode_camera),
        ComponentKind::DirectionalLight => scan(world, pick, index, memory, data, stale, |l| {
            Some(encode_light(l))
        }),
        ComponentKind::RigidBody => scan(world, pick, index, memory, data, stale, |b| {
            Some(encode_body(b))
        }),
        ComponentKind::Collider => scan(world, pick, index, memory, data, stale, |c| {
            Some(encode_collider(c))
        }),
        ComponentKind::Velocity => scan(world, pick, index, memory, data, stale, |v| {
            Some(encode_velocity(v))
        }),
        ComponentKind::ExternalForce => scan(world, pick, index, memory, data, stale, |f| {
            Some(encode_force(f))
        }),
        ComponentKind::ExternalImpulse => scan(world, pick, index, memory, data, stale, |i| {
            Some(encode_impulse(i))
        }),
    }
}

/// One pass over every module entity with `T`: the tick check is on Bevy's
/// dense tick column, and only wanted members are looked up and copied.
fn scan<T: Component, A: bytemuck::Pod>(
    world: &mut World,
    pick: Pick,
    index: &EntityHashMap<u32>,
    memory: &mut [u8],
    data: u32,
    stale: &mut Vec<Entity>,
    encode: impl Fn(&T) -> Option<A>,
) -> u32 {
    if index.is_empty() {
        return 0;
    }
    let mut copied = 0;
    let mut query = world.query_filtered::<(Entity, Ref<T>), With<ModuleOwned>>();
    for (entity, value) in query.iter(world) {
        if !pick.wants(value.last_changed()) {
            continue;
        }
        let Some(&row) = index.get(&entity) else {
            continue;
        };
        match encode(&value) {
            Some(abi) => {
                put_value(memory, data, row, bytemuck::bytes_of(&abi));
                copied += 1;
            }
            None => stale.push(entity),
        }
    }
    copied
}

/// Writes `value` as row `row` of the column at `data`. The column was
/// checked against `capacity`, and `row < len <= capacity`, but every write is
/// still bounds checked.
fn put_value(memory: &mut [u8], data: u32, row: u32, value: &[u8]) {
    let dst = (row as usize)
        .checked_mul(value.len())
        .and_then(|offset| offset.checked_add(data as usize))
        .and_then(|at| memory.get_mut(at..at.checked_add(value.len())?));
    if let Some(dst) = dst {
        dst.copy_from_slice(value);
    }
}

fn put_handle(memory: &mut [u8], handles: u32, row: usize, handle: Handle) {
    let bytes: [u8; HANDLE_LEN] = handle.to_le_bytes();
    put_value(memory, handles, crate::abi::u32_of(row), &bytes);
}

/// Offsets of the HOST fields of [`MirrorHeader`].
mod field {
    use core::mem::offset_of;

    use super::MirrorHeader;

    pub const LEN: usize = offset_of!(MirrorHeader, len);
    pub const SYNC_CODE: usize = offset_of!(MirrorHeader, sync_code);
    pub const FLAGS: usize = offset_of!(MirrorHeader, flags);
    pub const ADDED: usize = offset_of!(MirrorHeader, added);
    pub const REMOVED: usize = offset_of!(MirrorHeader, removed);
    pub const WRITEBACK_CODE: usize = offset_of!(MirrorHeader, writeback_code);
    pub const WRITTEN: usize = offset_of!(MirrorHeader, written);
    pub const REJECTED: usize = offset_of!(MirrorHeader, rejected);
    pub const FIRST_BAD_ROW: usize = offset_of!(MirrorHeader, first_bad_row);
}

/// Writes one HOST header field, if the header's fixed part is in bounds.
fn put_u32(memory: &mut [u8], header: u32, offset: usize, value: u32) {
    if span(memory.len(), header, MIRROR_HEADER_LEN).is_none() {
        return;
    }
    let at = header as usize + offset;
    if let Some(dst) = memory.get_mut(at..at + 4) {
        dst.copy_from_slice(&value.to_le_bytes());
    }
}

/// What the last writeback of a mirror did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WritebackStatus {
    /// 0, or why the writeback or its first bad row was rejected
    pub code: i32,
    /// dirty rows applied
    pub written: u32,
    /// dirty rows rejected
    pub rejected: u32,
    /// the first rejected row, `MIRROR_NO_ROW` if none
    pub first_bad_row: u32,
}

/// Writes back every mirror of a module and fills in each header's writeback
/// fields. `flush` skips mirrors the guest marked busy.
pub fn writeback_mirrors(
    world: &mut World,
    view: &ModuleView,
    mirrors: &mut MirrorRegistry,
    memory: &mut [u8],
    flush: bool,
) {
    for m in &mut mirrors.mirrors {
        let Some(terms) = view.queries.terms(m.query) else {
            continue;
        };
        let status = writeback_one(world, view, m, terms, memory, flush);
        if status.rejected > 0 {
            tracing::debug!(
                "Mirror {} writeback rejected {} rows, the first is row {} ({})",
                m.query,
                status.rejected,
                status.first_bad_row,
                status.code
            );
        }
        put_u32(
            memory,
            m.header_ptr,
            field::WRITEBACK_CODE,
            status.code.cast_unsigned(),
        );
        put_u32(memory, m.header_ptr, field::WRITTEN, status.written);
        put_u32(memory, m.header_ptr, field::REJECTED, status.rejected);
        put_u32(
            memory,
            m.header_ptr,
            field::FIRST_BAD_ROW,
            status.first_bad_row,
        );
    }
}

fn writeback_one(
    world: &mut World,
    view: &ModuleView,
    m: &mut Mirror,
    terms: &[(Access, ComponentKind)],
    memory: &mut [u8],
    flush: bool,
) -> WritebackStatus {
    let mut status = WritebackStatus {
        code: 0,
        written: 0,
        rejected: 0,
        first_bad_row: MIRROR_NO_ROW,
    };
    let layout = match read_layout(memory, m.header_ptr, terms) {
        Ok(layout) => layout,
        Err(e) => {
            tracing::debug!(
                "Mirror {} not written back: {}",
                m.query,
                snafu::Report::from_error(&e)
            );
            m.resync = true;
            status.code = MIRROR_BAD_HEADER;
            return status;
        }
    };
    if flush && layout.busy {
        status.code = MIRROR_BUSY;
        return status;
    }

    // rows the guest can have: the host's rows, if the last sync went through
    let rows = if m.resync || m.layout.is_none() {
        0
    } else {
        m.rows.len().min(layout.capacity as usize)
    };

    // a tick of its own, so the next sync can tell these writes apart
    world.increment_change_tick();
    let stamp = world.read_change_tick();

    for column in layout.columns.iter().filter(|c| c.access == Access::Write) {
        let Some(dirty) = column.dirty else {
            continue;
        };
        let size = column.kind.size();
        let id = column.kind.id();
        for word in 0..dirty_words(rows) {
            let at = dirty as usize + word * 8;
            let Some(bits) = memory.get(at..at + 8) else {
                break;
            };
            let mut bits = u64::from_le_bytes(bits.try_into().unwrap_or_default());
            // a whole 64 row group with nothing dirty is skipped here
            while bits != 0 {
                let row = word * 64 + bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if row >= rows {
                    break;
                }
                let result = write_row(world, view, m, id, column.data, size, row, memory);
                match result {
                    Ok(()) => status.written += 1,
                    Err(code) => {
                        status.rejected += 1;
                        if (crate::abi::u32_of(row)) < status.first_bad_row {
                            status.first_bad_row = crate::abi::u32_of(row);
                            status.code = code;
                        }
                    }
                }
            }
        }
        let len = dirty_words(layout.capacity as usize) * 8;
        if let Some(bits) = span(memory.len(), dirty, len).and_then(|r| memory.get_mut(r)) {
            bits.fill(0);
        }
    }

    world.increment_change_tick();
    m.echo = Some(stamp);
    status
}

/// Checks and writes one dirty row of one Write column.
#[allow(clippy::too_many_arguments)]
fn write_row(
    world: &mut World,
    view: &ModuleView,
    m: &Mirror,
    id: u32,
    data: u32,
    size: usize,
    row: usize,
    memory: &[u8],
) -> Result<(), i32> {
    let at = (data as usize).saturating_add(row.saturating_mul(size));
    let bytes = memory
        .get(at..at.saturating_add(size))
        .ok_or(MIRROR_BAD_HEADER)?;
    let value = decode_component(id, bytes)
        .map_err(|source| DirectError::BadComponent { id, source }.code())?;
    let &(handle, entity) = m.rows.get(row).ok_or(DIRECT_ROW_GONE)?;
    if view.table.state(handle) != Some(SlotState::Bound(entity)) {
        return Err(DIRECT_ROW_GONE);
    }
    let mut target = world.get_entity_mut(entity).map_err(|_| DIRECT_ROW_GONE)?;
    if !value.write(&mut target) {
        return Err(DIRECT_ROW_GONE);
    }
    Ok(())
}
