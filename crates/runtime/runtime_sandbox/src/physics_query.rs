//! Host side of physics queries and read-only handles (see
//! `terobit_v1_abi::ecs::physics` and `terobit_v1_abi::crosspoints::handles`).
//!
//! A query is decoded and checked from guest memory, run on
//! [`PhysicsWorld`], and each hit's entity turned into a handle: the
//! module's own handle for its own entity, otherwise a read-only one from
//! [`HandleTable::foreign_handle`]. Handing one out notes the module in the
//! entity's [`ForeignHeld`] marker, so a despawn reaches it as a notice.
//!
//! Every function here checks every guest value and returns an error instead
//! of panicking; [`query_code`] and [`handle_code`] turn the result into the
//! `i32` the guest sees. Guest memory is only written on success.

use bevy::ecs::{entity::Entity, world::World};
use runtime_consts::physics::{
    MAX_PHYSICS_QUERIES_PER_STAGE, MAX_PHYSICS_QUERY_COLLIDERS_PER_STAGE,
};
use runtime_physics::{
    ColliderShape, CollisionGroups, OverlapRequest, PhysicsWorld, QueryBudget, QueryFilterSpec,
    QueryHit as PhysicsHit, QueryRequestError, QueryShape, RayRequest, ShapeCastRequest,
};
use snafu::{ensure, OptionExt, ResultExt, Snafu};
use terobit_v1_abi::{
    ecs::{
        components::collider::{
            COLLIDER_SHAPE_CAPSULE, COLLIDER_SHAPE_CUBOID, COLLIDER_SHAPE_CYLINDER,
            COLLIDER_SHAPE_SPHERE,
        },
        physics::{
            QueryHit, QueryRequest, HIT_FOREIGN, HIT_HANDLE_REFUSED, QUERY_BAD_REQUEST,
            QUERY_BUFFER_TOO_SMALL, QUERY_FLAG_ALL, QUERY_FLAG_EXCLUDE, QUERY_FLAG_HOLLOW,
            QUERY_FLAG_SENSORS, QUERY_HIT_LEN, QUERY_LIMIT_REACHED, QUERY_OUT_OF_BOUNDS,
            QUERY_REQUEST_LEN, QUERY_UNAVAILABLE,
        },
    },
    handles::{
        Handle, HANDLE_BAD_LENGTH, HANDLE_NOT_FOREIGN, HANDLE_OUT_OF_BOUNDS, HANDLE_STALE,
        HANDLE_UNAVAILABLE, HANDLE_UNKNOWN_COMPONENT, NULL_HANDLE,
    },
};

use crate::{
    commands::util::decode_components::ComponentKind,
    handles::{HandleTable, SlotState},
    owned::{ForeignHeld, ModuleId, ModuleOwned},
};

/// Which query a call runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryKind {
    /// the nearest hit along a ray
    Raycast,
    /// every hit along a ray
    RaycastAll,
    /// the nearest hit of a swept shape
    Shapecast,
    /// every collider touching a shape
    Overlap,
}

impl QueryKind {
    /// the query's name, for logs
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Raycast => "raycast",
            Self::RaycastAll => "raycast_all",
            Self::Shapecast => "shapecast",
            Self::Overlap => "overlap",
        }
    }
}

/// A query call that can't be done. Each maps to one `QUERY_*` code.
#[derive(Debug, Snafu)]
pub enum QueryError {
    /// guest range `ptr`+`len` is out of guest memory bounds (`memory_len`
    /// bytes)
    #[snafu(display(
        "guest range {ptr}+{len} is out of guest memory bounds ({memory_len} bytes)"
    ))]
    OutOfBounds {
        /// the guest pointer involved
        ptr: u32,
        /// length in bytes
        len: i64,
        /// the guest memory's length in bytes
        memory_len: usize,
    },

    /// the request has unknown flags `flags`
    #[snafu(display("the request has unknown flags {flags:#x}"))]
    UnknownFlags {
        /// the flag bits found
        flags: u32,
    },

    /// the request has unknown shape `shape`
    #[snafu(display("the request has unknown shape {shape}"))]
    UnknownShape {
        /// the shape involved
        shape: u32,
    },

    /// the request's size\[`index`] is set, which its shape doesn't use
    #[snafu(display("the request's size[{index}] is set, which its shape doesn't use"))]
    UnusedSize {
        /// the index involved
        index: usize,
    },

    /// the request isn't allowed
    #[snafu(display("the request isn't allowed"))]
    BadRequest {
        /// the error underneath
        source: QueryRequestError,
    },

    /// the exclude handle {{ slot: `handle.slot`, generation:
    /// `handle.generation` }} names no entity
    #[snafu(display(
        "the exclude handle {{ slot: {}, generation: {} }} names no entity",
        handle.slot,
        handle.generation
    ))]
    BadExclude {
        /// the handle involved
        handle: Handle,
    },

    /// the hit buffer is `len` bytes, too small for one `QUERY_HIT_LEN` byte
    /// hit
    #[snafu(display("the hit buffer is {len} bytes, too small for one {QUERY_HIT_LEN} byte hit"))]
    BufferTooSmall {
        /// length in bytes
        len: i32,
    },

    /// the module already made `MAX_PHYSICS_QUERIES_PER_STAGE` queries this
    /// stage
    #[snafu(display(
        "the module already made {MAX_PHYSICS_QUERIES_PER_STAGE} queries this stage"
    ))]
    LimitReached,

    /// the module's queries this stage reached more than
    /// `MAX_PHYSICS_QUERY_COLLIDERS_PER_STAGE` colliders
    #[snafu(display(
        "the module's queries this stage reached more than {MAX_PHYSICS_QUERY_COLLIDERS_PER_STAGE} colliders"
    ))]
    BudgetSpent,

    /// there is no physics, or the world isn't reachable outside a module call
    #[snafu(display("there is no physics, or the world isn't reachable outside a module call"))]
    Unavailable,
}

impl QueryError {
    /// The `QUERY_*` code the guest sees.
    #[must_use]
    pub const fn code(&self) -> i32 {
        match self {
            Self::OutOfBounds { .. } => QUERY_OUT_OF_BOUNDS,
            Self::UnknownFlags { .. }
            | Self::UnknownShape { .. }
            | Self::UnusedSize { .. }
            | Self::BadRequest { .. }
            | Self::BadExclude { .. } => QUERY_BAD_REQUEST,
            Self::BufferTooSmall { .. } => QUERY_BUFFER_TOO_SMALL,
            Self::LimitReached | Self::BudgetSpent => QUERY_LIMIT_REACHED,
            Self::Unavailable => QUERY_UNAVAILABLE,
        }
    }
}

/// Turns a query's result into the `i32` the guest sees. Errors are logged
/// at debug: a module can make them every frame, and it gets the code anyway.
pub fn query_code(kind: QueryKind, result: Result<i32, QueryError>) -> i32 {
    match result {
        Ok(v) => v,
        Err(e) => {
            tracing::debug!(
                "Guest `{}` failed with {}: {}",
                kind.name(),
                e.code(),
                snafu::Report::from_error(&e)
            );
            e.code()
        }
    }
}

/// The byte range `ptr..ptr + len` of guest memory, if it is inside it.
fn span(memory_len: usize, ptr: i32, len: i64) -> Option<std::ops::Range<usize>> {
    let start = ptr.cast_unsigned() as usize;
    let len = usize::try_from(len).ok()?;
    let end = start.checked_add(len)?;
    (end <= memory_len).then_some(start..end)
}

/// The shape a request names, sizes unchecked; unused sizes must be 0.
fn request_shape(request: &QueryRequest) -> Result<ColliderShape, QueryError> {
    let [x, y, z] = request.size;
    let (shape, used) = match request.shape {
        COLLIDER_SHAPE_CUBOID => (
            ColliderShape::Cuboid {
                half_extents: [x, y, z],
            },
            3,
        ),
        COLLIDER_SHAPE_SPHERE => (ColliderShape::Sphere { radius: x }, 1),
        COLLIDER_SHAPE_CAPSULE => (
            ColliderShape::Capsule {
                half_height: x,
                radius: y,
            },
            2,
        ),
        COLLIDER_SHAPE_CYLINDER => (
            ColliderShape::Cylinder {
                half_height: x,
                radius: y,
            },
            2,
        ),
        shape => return UnknownShapeSnafu { shape }.fail(),
    };
    for (index, part) in request.size.iter().enumerate().skip(used) {
        ensure!(part.to_bits() == 0, UnusedSizeSnafu { index });
    }
    Ok(shape)
}

fn query_shape(request: &QueryRequest) -> Result<QueryShape, QueryError> {
    QueryShape::new(request_shape(request)?, request.position, request.rotation)
        .context(BadRequestSnafu)
}

/// What one module call needs from its module for a query.
pub struct Caller<'a> {
    /// the calling module
    pub module: ModuleId,
    /// the calling module's handle table, for handing out handles to hits
    pub table: &'a mut HandleTable,
    /// queries made this stage
    pub queries: &'a mut u32,
    /// colliders this stage's queries may still reach
    pub budget: &'a mut QueryBudget,
}

/// Runs one query: checks the call count, reads and checks the request,
/// queries physics, hands out handles for the hits that fit in the buffer
/// and writes them. Returns how many were written.
///
/// # Errors
///
/// Returns a [`QueryError`] saying what was wrong with the call.
#[allow(clippy::too_many_arguments)]
#[allow(
    clippy::needless_pass_by_value,
    reason = "bevy system params are taken by value"
)]
#[allow(
    clippy::too_many_lines,
    reason = "one query: validate, dispatch by kind, write hits back"
)]
pub fn run(
    kind: QueryKind,
    world: &mut World,
    caller: Caller,
    memory: &mut [u8],
    request_ptr: i32,
    hits_ptr: i32,
    hits_len: i32,
) -> Result<i32, QueryError> {
    ensure!(
        *caller.queries < MAX_PHYSICS_QUERIES_PER_STAGE,
        LimitReachedSnafu
    );
    ensure!(caller.budget.remaining() > 0, BudgetSpentSnafu);
    *caller.queries += 1;

    let memory_len = memory.len();
    let request_range = span(
        memory_len,
        request_ptr,
        crate::abi::i64_of(QUERY_REQUEST_LEN),
    )
    .context(OutOfBoundsSnafu {
        ptr: request_ptr.cast_unsigned(),
        len: crate::abi::i64_of(QUERY_REQUEST_LEN),
        memory_len,
    })?;
    let hits_range = span(memory_len, hits_ptr, i64::from(hits_len)).context(OutOfBoundsSnafu {
        ptr: hits_ptr.cast_unsigned(),
        len: i64::from(hits_len),
        memory_len,
    })?;
    let capacity = hits_range.len() / QUERY_HIT_LEN;
    ensure!(capacity > 0, BufferTooSmallSnafu { len: hits_len });
    let request: QueryRequest = match memory.get(request_range) {
        Some(bytes) => bytemuck::pod_read_unaligned(bytes),
        None => {
            return OutOfBoundsSnafu {
                ptr: request_ptr.cast_unsigned(),
                len: crate::abi::i64_of(QUERY_REQUEST_LEN),
                memory_len,
            }
            .fail();
        }
    };

    ensure!(
        request.flags & !QUERY_FLAG_ALL == 0,
        UnknownFlagsSnafu {
            flags: request.flags
        }
    );
    let exclude = if request.flags & QUERY_FLAG_EXCLUDE != 0 {
        let handle = request.exclude;
        let entity = caller
            .table
            .entity_of(handle)
            .filter(|entity| world.get_entity(*entity).is_ok())
            .context(BadExcludeSnafu { handle })?;
        Some(entity)
    } else {
        None
    };
    let filter = QueryFilterSpec {
        groups: CollisionGroups {
            memberships: request.memberships,
            filter: request.filter,
        },
        sensors: request.flags & QUERY_FLAG_SENSORS != 0,
        exclude,
    };

    let found = {
        let physics = world
            .get_resource::<PhysicsWorld>()
            .context(UnavailableSnafu)?;
        match kind {
            QueryKind::Raycast | QueryKind::RaycastAll => {
                let solid = request.flags & QUERY_FLAG_HOLLOW == 0;
                let ray = RayRequest::new(
                    request.position,
                    request.direction,
                    request.max_distance,
                    solid,
                    filter,
                )
                .context(BadRequestSnafu)?;
                if kind == QueryKind::Raycast {
                    physics
                        .raycast_within(&ray, caller.budget)
                        .map(|hit| hit.into_iter().collect())
                } else {
                    physics.raycast_all_within(&ray, caller.budget)
                }
            }
            QueryKind::Shapecast => {
                let cast = ShapeCastRequest::new(
                    query_shape(&request)?,
                    request.direction,
                    request.max_distance,
                    filter,
                )
                .context(BadRequestSnafu)?;
                physics
                    .shapecast_within(&cast, caller.budget)
                    .map(|hit| hit.into_iter().collect::<Vec<_>>())
            }
            QueryKind::Overlap => physics.overlap_within(
                &OverlapRequest::new(query_shape(&request)?, filter),
                caller.budget,
            ),
        }
        // a query that ran out of budget returns nothing; later ones fail
        // before they run
        .map_err(|_| QueryError::BudgetSpent)?
    };

    // the nearest that fit; only these get handles
    let hits: Vec<QueryHit> = found
        .iter()
        .take(capacity)
        .map(|hit| abi_hit(world, caller.module, caller.table, hit))
        .collect();
    let bytes: &[u8] = bytemuck::cast_slice(&hits);
    if let Some(dst) = memory.get_mut(hits_range.start..hits_range.start + bytes.len()) {
        dst.copy_from_slice(bytes);
    }
    Ok(crate::abi::i32_of(hits.len()))
}

/// A physics hit in the ABI layout, with the handle the module gets for it.
fn abi_hit(
    world: &mut World,
    module: ModuleId,
    table: &mut HandleTable,
    hit: &PhysicsHit,
) -> QueryHit {
    let (handle, flags) = handle_for(world, module, table, hit.entity);
    QueryHit {
        handle,
        flags,
        point: hit.point,
        normal: hit.normal,
        distance: hit.distance,
    }
}

/// The handle `module` gets for a hit on `entity`, and its `HIT_*` flags:
/// its own handle for its own entity; otherwise a read-only one, noted in
/// the entity's [`ForeignHeld`], or none if the module can't hold more.
pub fn handle_for(
    world: &mut World,
    module: ModuleId,
    table: &mut HandleTable,
    entity: Entity,
) -> (Handle, u32) {
    if let Some(owned) = world.get::<ModuleOwned>(entity)
        && owned.module == module
        && table.state(owned.handle) == Some(SlotState::Bound(entity))
    {
        return (owned.handle, 0);
    }
    let handle = match table.foreign_handle(entity) {
        Ok(handle) => handle,
        Err(e) => {
            tracing::debug!(
                "Module can't hold another read-only handle, its hit on {entity} gets none: {}",
                snafu::Report::from_error(&e)
            );
            return (NULL_HANDLE, HIT_FOREIGN | HIT_HANDLE_REFUSED);
        }
    };
    match world.get_entity_mut(entity) {
        Ok(mut target) => match target.get_mut::<ForeignHeld>() {
            Some(mut held) => held.add(module, handle),
            None => {
                target.insert(ForeignHeld(vec![(module, handle)]));
            }
        },
        Err(e) => {
            // physics only reports entities that exist, so this is a host bug;
            // the slot goes back rather than naming nothing
            tracing::error!("Query hit {entity}, which doesn't exist: {e}");
            if let Err(e) = table.free(handle) {
                tracing::error!(
                    "Failed to free the read-only handle of a missing entity: {}",
                    snafu::Report::from_error(&e)
                );
            }
            return (NULL_HANDLE, HIT_FOREIGN | HIT_HANDLE_REFUSED);
        }
    }
    (handle, HIT_FOREIGN)
}

/// A `handle_get` or `handle_release` call that can't be done. Each maps to
/// one `HANDLE_*` code.
#[derive(Debug, Snafu)]
pub enum HandleCallError {
    /// guest range `ptr`+`len` is out of guest memory bounds (`memory_len`
    /// bytes)
    #[snafu(display(
        "guest range {ptr}+{len} is out of guest memory bounds ({memory_len} bytes)"
    ))]
    HandleOutOfBounds {
        /// the guest pointer involved
        ptr: u32,
        /// length in bytes
        len: i32,
        /// the guest memory's length in bytes
        memory_len: usize,
    },

    /// component `id` is `expected` bytes, the out length is `got`
    #[snafu(display("component {id} is {expected} bytes, the out length is {got}"))]
    HandleBadLength {
        /// the id involved
        id: u32,
        /// what was expected
        expected: usize,
        /// what was given
        got: i32,
    },

    /// unknown component id `id`
    #[snafu(display("unknown component id {id}"))]
    HandleUnknownComponent {
        /// the id involved
        id: u32,
    },

    /// handle {{ slot: `handle.slot`, generation: `handle.generation` }} names
    /// no entity
    #[snafu(display(
        "handle {{ slot: {}, generation: {} }} names no entity",
        handle.slot,
        handle.generation
    ))]
    Stale {
        /// the handle involved
        handle: Handle,
    },

    /// handle {{ slot: `handle.slot`, generation: `handle.generation` }} is the
    /// module's own, not a read-only one
    #[snafu(display(
        "handle {{ slot: {}, generation: {} }} is the module's own, not a read-only one",
        handle.slot,
        handle.generation
    ))]
    NotForeign {
        /// the handle involved
        handle: Handle,
    },

    /// the world isn't reachable outside a module call
    #[snafu(display("the world isn't reachable outside a module call"))]
    HandleUnavailable,
}

impl HandleCallError {
    /// The `HANDLE_*` code the guest sees.
    #[must_use]
    pub const fn code(&self) -> i32 {
        match self {
            Self::HandleOutOfBounds { .. } => HANDLE_OUT_OF_BOUNDS,
            Self::HandleBadLength { .. } => HANDLE_BAD_LENGTH,
            Self::HandleUnknownComponent { .. } => HANDLE_UNKNOWN_COMPONENT,
            Self::Stale { .. } => HANDLE_STALE,
            Self::NotForeign { .. } => HANDLE_NOT_FOREIGN,
            Self::HandleUnavailable => HANDLE_UNAVAILABLE,
        }
    }
}

/// [`query_code`] for the handle calls.
pub fn handle_code(call: &'static str, result: Result<i32, HandleCallError>) -> i32 {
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

/// `handle_get`: copies one component of the entity `handle` names, owned
/// or read-only, into guest memory. Returns its size, or 0 if the entity
/// doesn't have it.
///
/// # Errors
///
/// Returns a [`HandleCallError`] saying what failed.
#[allow(clippy::too_many_arguments)]
pub fn get(
    world: &World,
    table: &HandleTable,
    memory: &mut [u8],
    handle: Handle,
    component: i32,
    out_ptr: i32,
    out_len: i32,
) -> Result<i32, HandleCallError> {
    let id = component.cast_unsigned();
    let kind = ComponentKind::from_id(id)
        .ok()
        .context(HandleUnknownComponentSnafu { id })?;
    let size = kind.size();
    ensure!(
        i64::from(out_len) == crate::abi::i64_of(size),
        HandleBadLengthSnafu {
            id,
            expected: size,
            got: out_len
        }
    );
    let memory_len = memory.len();
    let range = span(memory_len, out_ptr, i64::from(out_len)).context(HandleOutOfBoundsSnafu {
        ptr: out_ptr.cast_unsigned(),
        len: out_len,
        memory_len,
    })?;
    let entity = table
        .entity_of(handle)
        .and_then(|entity| world.get_entity(entity).ok())
        .context(StaleSnafu { handle })?;
    let mut out = Vec::with_capacity(size);
    if !kind.encode(entity, &mut out) {
        return Ok(0);
    }
    match memory.get_mut(range) {
        Some(dst) if dst.len() == out.len() => dst.copy_from_slice(&out),
        _ => {
            return HandleOutOfBoundsSnafu {
                ptr: out_ptr.cast_unsigned(),
                len: out_len,
                memory_len,
            }
            .fail();
        }
    }
    Ok(crate::abi::i32_of(size))
}

/// `handle_release`: drops a read-only handle and takes the module off its
/// entity's [`ForeignHeld`], removing the marker with the last holder.
///
/// # Errors
///
/// Returns a [`HandleCallError`] saying what failed.
pub fn release(
    world: &mut World,
    module: ModuleId,
    table: &mut HandleTable,
    handle: Handle,
) -> Result<i32, HandleCallError> {
    match table.state(handle) {
        Some(SlotState::Foreign(_)) => {}
        Some(SlotState::Bound(_)) => return NotForeignSnafu { handle }.fail(),
        _ => return StaleSnafu { handle }.fail(),
    }
    let entity = table
        .release_foreign(handle)
        .ok()
        .context(StaleSnafu { handle })?;
    if let Ok(mut target) = world.get_entity_mut(entity) {
        let empty = match target.get_mut::<ForeignHeld>() {
            Some(mut held) => {
                held.remove(module, handle);
                held.0.is_empty()
            }
            None => false,
        };
        // the list is empty, so the removal observer logs nothing
        if empty {
            target.remove::<ForeignHeld>();
        }
    }
    Ok(0)
}
