//! Physics queries: raycasts, shape casts and overlaps against every collider
//! in the world, this module's and everyone else's.
//!
//! And contact notices: [`contacts`] lists when this module's colliders that
//! [report events](crate::ecs::components::Collider::report_events) started or
//! stopped touching something.
//!
//! ```ignore
//! use terobit_v1::physics::{self, Target};
//!
//! if let Some(hit) = physics::raycast([0.0, 10.0, 0.0], [0.0, -1.0, 0.0], 50.0) {
//!     match hit.target {
//!         Some(Target::Own(entity)) => entity.despawn(),
//!         Some(Target::Foreign(other)) => {
//!             let where_it_is = other.get::<Transform>();
//!         }
//!         None => {} // no handle to spare, see `Hit::target`
//!     }
//! }
//! ```
//!
//! A query sees the world as the last physics tick left it: in pre-physics,
//! the end of the previous tick, so this stage's own spawns and moves aren't
//! in it yet; in post-physics, this tick's result; in the render stages, the
//! last tick. A module may make `MAX_PHYSICS_QUERIES_PER_STAGE` (1,024)
//! queries per stage.

use core::fmt;

mod contacts;
pub use contacts::{contacts, ContactEvent, ContactKind, Contacts};
use terobit_v1_abi::{
    ecs::physics::{
        QueryHit, QueryRequest, HIT_FOREIGN, HIT_HANDLE_REFUSED, MAX_QUERY_HITS, QUERY_BAD_REQUEST,
        QUERY_BUFFER_TOO_SMALL, QUERY_FLAG_EXCLUDE, QUERY_FLAG_HOLLOW, QUERY_FLAG_SENSORS,
        QUERY_LIMIT_REACHED, QUERY_OUT_OF_BOUNDS, QUERY_UNAVAILABLE,
    },
    handles::{
        Handle, HANDLE_BAD_LENGTH, HANDLE_NOT_FOREIGN, HANDLE_OUT_OF_BOUNDS, HANDLE_STALE,
        HANDLE_UNAVAILABLE, HANDLE_UNKNOWN_COMPONENT, NULL_HANDLE,
    },
};

use crate::ecs::{
    components::{Collider, Component},
    Entity,
};

/// What a query may hit. The default hits every collision group, skips
/// sensors and excludes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueryFilter {
    memberships: u32,
    filter: u32,
    flags: u32,
    exclude: Handle,
}

impl Default for QueryFilter {
    fn default() -> Self {
        Self::new()
    }
}

impl QueryFilter {
    /// a filter that hits every collider
    #[must_use]
    pub const fn new() -> Self {
        Self {
            memberships: u32::MAX,
            filter: u32::MAX,
            flags: 0,
            exclude: NULL_HANDLE,
        }
    }

    /// The query's collision groups. It hits a collider when the collider's
    /// memberships share a bit with `filter` and its filter shares a bit
    /// with `memberships`, the test colliders use with each other.
    #[must_use]
    pub const fn groups(mut self, memberships: u32, filter: u32) -> Self {
        self.memberships = memberships;
        self.filter = filter;
        self
    }

    /// Whether sensors are hit too. Off by default.
    #[must_use]
    pub const fn sensors(mut self, on: bool) -> Self {
        self.flags = set(self.flags, QUERY_FLAG_SENSORS, on);
        self
    }

    /// For rays: whether one starting inside a shape hits its surface on the
    /// way out (hollow) instead of hitting it at distance 0 (solid, the
    /// default).
    #[must_use]
    pub const fn hollow(mut self, on: bool) -> Self {
        self.flags = set(self.flags, QUERY_FLAG_HOLLOW, on);
        self
    }

    /// Never hits `entity`, e.g. the one shooting.
    #[must_use]
    pub const fn exclude(mut self, entity: Entity) -> Self {
        self.flags |= QUERY_FLAG_EXCLUDE;
        self.exclude = entity.handle();
        self
    }

    /// Never hits `entity`, which this module doesn't own.
    #[must_use]
    pub const fn exclude_foreign(mut self, entity: ForeignEntity) -> Self {
        self.flags |= QUERY_FLAG_EXCLUDE;
        self.exclude = entity.0;
        self
    }
}

const fn set(flags: u32, bit: u32, on: bool) -> u32 {
    if on {
        flags | bit
    } else {
        flags & !bit
    }
}

/// A read-only handle to an entity this module doesn't own, from a query hit.
///
/// Its components can be read; it can't be changed or despawned through it. The
/// same entity always comes back with the same handle until it despawns, which
/// the module hears about as a despawn notice like for its own, or until it is
/// [`release`](Self::release)d.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ForeignEntity(Handle);

impl ForeignEntity {
    /// The slot in this module's handle table.
    #[must_use]
    pub const fn slot(&self) -> u32 {
        self.0.slot
    }

    /// How many times the slot has been reused.
    #[must_use]
    pub const fn generation(&self) -> u32 {
        self.0.generation
    }

    /// Reads the entity's `C` now: `Ok(None)` if it doesn't have one.
    ///
    /// # Errors
    ///
    /// Returns a [`HandleError`] saying what failed.
    pub fn get<C: Component + bytemuck::Pod>(&self) -> Result<Option<C>, HandleError> {
        handle_get(self.0)
    }

    /// Drops this handle, freeing its slot for others. It goes stale; a
    /// later hit on the entity gets a new one. A module holds at most
    /// `MAX_MODULE_FOREIGN_HANDLES` (8,192), so one that queries many
    /// entities should release those it's done with.
    ///
    /// # Errors
    ///
    /// Returns a [`HandleError`] saying what failed.
    pub fn release(self) -> Result<(), HandleError> {
        match host::handle_release(self.0.slot.cast_signed(), self.0.generation.cast_signed()) {
            0 => Ok(()),
            code => Err(HandleError::from_code(code)),
        }
    }
}

/// What a hit names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Target {
    /// One of this module's own entities.
    Own(Entity),
    /// An entity another module, or the host, owns. Read-only.
    Foreign(ForeignEntity),
}

/// One thing a query hit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    /// What was hit. `None` when the module already holds as many read-only
    /// handles as it may: the hit is still reported, with no handle.
    pub target: Option<Target>,
    /// Where it was hit, in world space. For an overlap, the hit collider's
    /// center.
    pub point: [f32; 3],
    /// The hit surface's outward normal in world space. Zero for overlaps
    /// and for hits at distance 0.
    pub normal: [f32; 3],
    /// Meters along the ray or cast. 0 for overlaps.
    pub distance: f32,
}

impl Hit {
    const fn from_abi(hit: &QueryHit) -> Self {
        let target = if hit.flags & HIT_HANDLE_REFUSED != 0 || hit.handle.is_null() {
            None
        } else if hit.flags & HIT_FOREIGN != 0 {
            Some(Target::Foreign(ForeignEntity(hit.handle)))
        } else {
            Some(Target::Own(Entity::from_handle(hit.handle)))
        };
        Self {
            target,
            point: hit.point,
            normal: hit.normal,
            distance: hit.distance,
        }
    }

    /// Whether the hit entity is one this module doesn't own. True for a hit
    /// with no handle too: the module's own entities always get one.
    #[must_use]
    pub const fn is_foreign(&self) -> bool {
        !matches!(self.target, Some(Target::Own(_)))
    }
}

/// Why a query failed. See `terobit_v1_abi::ecs::physics` for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryError {
    /// a pointer and length reached outside guest memory
    OutOfBounds,
    /// Something in the request isn't allowed: a non-finite value, a zero
    /// direction or rotation, a distance past 10,000 m, or an excluded
    /// entity that is gone.
    BadRequest,
    /// the hit buffer has no room
    BufferTooSmall,
    /// This stage already made `MAX_PHYSICS_QUERIES_PER_STAGE` queries.
    LimitReached,
    /// No physics in this runtime.
    Unavailable,
    /// A code this SDK doesn't know, from a newer host.
    Other(i32),
}

impl QueryError {
    const fn from_code(code: i32) -> Self {
        match code {
            QUERY_OUT_OF_BOUNDS => Self::OutOfBounds,
            QUERY_BAD_REQUEST => Self::BadRequest,
            QUERY_BUFFER_TOO_SMALL => Self::BufferTooSmall,
            QUERY_LIMIT_REACHED => Self::LimitReached,
            QUERY_UNAVAILABLE => Self::Unavailable,
            code => Self::Other(code),
        }
    }
}

impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "physics query failed: {self:?}")
    }
}

impl core::error::Error for QueryError {}

/// Why reading or releasing a handle failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandleError {
    /// a pointer and length reached outside guest memory
    OutOfBounds,
    /// a length didn't match the component
    BadLength,
    /// a component id isn't known
    UnknownComponent,
    /// The entity is gone, or the handle was released.
    Stale,
    /// Only read-only handles can be released.
    NotForeign,
    /// no physics in this runtime
    Unavailable,
    /// A code this SDK doesn't know, from a newer host.
    Other(i32),
}

impl HandleError {
    const fn from_code(code: i32) -> Self {
        match code {
            HANDLE_OUT_OF_BOUNDS => Self::OutOfBounds,
            HANDLE_BAD_LENGTH => Self::BadLength,
            HANDLE_UNKNOWN_COMPONENT => Self::UnknownComponent,
            HANDLE_STALE => Self::Stale,
            HANDLE_NOT_FOREIGN => Self::NotForeign,
            HANDLE_UNAVAILABLE => Self::Unavailable,
            code => Self::Other(code),
        }
    }
}

impl fmt::Display for HandleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "handle call failed: {self:?}")
    }
}

impl core::error::Error for HandleError {}

/// `handle_get` for any handle.
pub(crate) fn handle_get<C: Component + bytemuck::Pod>(
    handle: Handle,
) -> Result<Option<C>, HandleError> {
    let mut value = C::zeroed();
    let bytes = bytemuck::bytes_of_mut(&mut value);
    let code = host::handle_get(
        handle.slot.cast_signed(),
        handle.generation.cast_signed(),
        C::ID.cast_signed(),
        bytes.as_mut_ptr() as i32,
        crate::abi::i32_of(bytes.len()),
    );
    match code {
        0 => Ok(None),
        code if code > 0 => Ok(Some(value)),
        code => Err(HandleError::from_code(code)),
    }
}

const fn request(position: [f32; 3], filter: &QueryFilter) -> QueryRequest {
    QueryRequest {
        position,
        rotation: [0.0, 0.0, 0.0, 1.0],
        direction: [0.0; 3],
        max_distance: 0.0,
        shape: 0,
        size: [0.0; 3],
        memberships: filter.memberships,
        filter: filter.filter,
        flags: filter.flags,
        exclude: filter.exclude,
    }
}

const fn with_shape(
    mut request: QueryRequest,
    shape: &Collider,
    rotation: [f32; 4],
) -> QueryRequest {
    let (tag, size) = shape.shape_parts();
    request.shape = tag;
    request.size = size;
    request.rotation = rotation;
    request
}

type Call = fn(i32, i32, i32) -> i32;

/// Runs one query into `out`, replacing what it held.
fn run(
    call: Call,
    request: &QueryRequest,
    out: &mut Vec<Hit>,
    max: usize,
) -> Result<usize, QueryError> {
    let mut hits = vec![QueryHit::zeroed_hit(); max.clamp(1, MAX_QUERY_HITS as usize)];
    let bytes: &mut [u8] = bytemuck::cast_slice_mut(&mut hits);
    let code = call(
        std::ptr::from_ref::<QueryRequest>(request) as i32,
        bytes.as_mut_ptr() as i32,
        crate::abi::i32_of(bytes.len()),
    );
    if code < 0 {
        return Err(QueryError::from_code(code));
    }
    let n = crate::abi::usize_of(code).min(hits.len());
    out.clear();
    out.extend(hits.iter().take(n).map(Hit::from_abi));
    Ok(n)
}

trait Zeroed {
    fn zeroed_hit() -> Self;
}

impl Zeroed for QueryHit {
    fn zeroed_hit() -> Self {
        bytemuck::Zeroable::zeroed()
    }
}

fn first(call: Call, request: &QueryRequest) -> Result<Option<Hit>, QueryError> {
    let mut out = Vec::with_capacity(1);
    run(call, request, &mut out, 1)?;
    Ok(out.first().copied())
}

/// The nearest collider a ray from `origin` along `direction` hits within
/// `max_distance` meters, skipping sensors. `None` if nothing is hit, or the
/// query failed; use [`try_raycast`] to tell those apart.
#[must_use]
pub fn raycast(origin: [f32; 3], direction: [f32; 3], max_distance: f32) -> Option<Hit> {
    try_raycast(origin, direction, max_distance, &QueryFilter::new())
        .ok()
        .flatten()
}

/// [`raycast`] with a filter, reporting failures.
///
/// # Errors
///
/// Returns a [`QueryError`] saying what failed.
pub fn try_raycast(
    origin: [f32; 3],
    direction: [f32; 3],
    max_distance: f32,
    filter: &QueryFilter,
) -> Result<Option<Hit>, QueryError> {
    let mut request = request(origin, filter);
    request.direction = direction;
    request.max_distance = max_distance;
    first(host::raycast, &request)
}

/// Every collider the ray passes through, nearest first, into `out` (which
/// is cleared first). At most `MAX_QUERY_HITS` (256). Returns how many.
///
/// # Errors
///
/// Returns a [`QueryError`] saying what failed.
pub fn raycast_all(
    origin: [f32; 3],
    direction: [f32; 3],
    max_distance: f32,
    filter: &QueryFilter,
    out: &mut Vec<Hit>,
) -> Result<usize, QueryError> {
    let mut request = request(origin, filter);
    request.direction = direction;
    request.max_distance = max_distance;
    run(host::raycast_all, &request, out, MAX_QUERY_HITS as usize)
}

/// The first collider `shape` hits as it sweeps from `position`, turned by
/// `rotation` (`[x, y, z, w]`), along `direction` for up to `max_distance`
/// meters.
///
/// Only the collider's shape and sizes are used. A shape that starts touching
/// something hits it at distance 0.
///
/// # Errors
///
/// Returns a [`QueryError`] saying what failed.
pub fn shapecast(
    shape: &Collider,
    position: [f32; 3],
    rotation: [f32; 4],
    direction: [f32; 3],
    max_distance: f32,
    filter: &QueryFilter,
) -> Result<Option<Hit>, QueryError> {
    let mut request = with_shape(request(position, filter), shape, rotation);
    request.direction = direction;
    request.max_distance = max_distance;
    first(host::shapecast, &request)
}

/// Every collider touching `shape` at `position`, turned by `rotation`, in
/// the order they were spawned, into `out` (which is cleared first). At most
/// `MAX_QUERY_HITS` (256). Returns how many.
///
/// # Errors
///
/// Returns a [`QueryError`] saying what failed.
pub fn overlap(
    shape: &Collider,
    position: [f32; 3],
    rotation: [f32; 4],
    filter: &QueryFilter,
    out: &mut Vec<Hit>,
) -> Result<usize, QueryError> {
    let request = with_shape(request(position, filter), shape, rotation);
    run(host::overlap, &request, out, MAX_QUERY_HITS as usize)
}

/// The raw host calls. Off wasm32 they panic, like every host call.
#[allow(unused_variables)]
mod host {
    #[cfg(target_arch = "wasm32")]
    use terobit_v1_abi::crosspoints::{handles, physics};

    macro_rules! host_call {
        ($module:ident :: $name:ident($($arg:ident),*)) => {
            pub(super) fn $name($($arg: i32),*) -> i32 {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    crate::outside_sandbox(stringify!($name));
                    0
                }
                // SAFETY: the host only touches the guest memory the pointer
                // and length arguments name, during the call, and checks
                // both.
                #[cfg(target_arch = "wasm32")]
                unsafe {
                    $module::$name($($arg),*)
                }
            }
        };
    }

    host_call!(physics::raycast(request_ptr, hits_ptr, hits_len));
    host_call!(physics::raycast_all(request_ptr, hits_ptr, hits_len));
    host_call!(physics::shapecast(request_ptr, hits_ptr, hits_len));
    host_call!(physics::overlap(request_ptr, hits_ptr, hits_len));
    host_call!(handles::handle_get(
        slot, generation, component, out_ptr, out_len
    ));
    host_call!(handles::handle_release(slot, generation));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn abi_hit(handle: Handle, flags: u32) -> QueryHit {
        QueryHit {
            handle,
            flags,
            point: [1.0, 2.0, 3.0],
            normal: [0.0, 1.0, 0.0],
            distance: 4.0,
        }
    }

    #[test]
    fn hits_name_own_foreign_and_refused_targets() {
        let handle = Handle {
            slot: 3,
            generation: 1,
        };
        let own = Hit::from_abi(&abi_hit(handle, 0));
        assert_eq!(own.target, Some(Target::Own(Entity::from_handle(handle))));
        assert!(!own.is_foreign());
        assert_eq!(
            (own.point, own.normal, own.distance),
            ([1.0, 2.0, 3.0], [0.0, 1.0, 0.0], 4.0)
        );
        let foreign = Hit::from_abi(&abi_hit(handle, HIT_FOREIGN));
        assert_eq!(foreign.target, Some(Target::Foreign(ForeignEntity(handle))));
        assert!(foreign.is_foreign());
        let refused = Hit::from_abi(&abi_hit(NULL_HANDLE, HIT_FOREIGN | HIT_HANDLE_REFUSED));
        assert_eq!(refused.target, None);
        assert!(refused.is_foreign());
    }

    #[test]
    fn filters_and_shapes_fill_the_request() {
        let filter = QueryFilter::new()
            .groups(0b01, 0b10)
            .sensors(true)
            .hollow(true)
            .exclude(Entity::from_handle(Handle {
                slot: 7,
                generation: 2,
            }));
        let r = with_shape(
            request([1.0, 2.0, 3.0], &filter),
            &Collider::capsule(0.5, 0.25),
            [0.0, 1.0, 0.0, 0.0],
        );
        assert_eq!((r.memberships, r.filter), (0b01, 0b10));
        assert_eq!(
            r.flags,
            QUERY_FLAG_SENSORS | QUERY_FLAG_HOLLOW | QUERY_FLAG_EXCLUDE
        );
        assert_eq!(
            r.exclude,
            Handle {
                slot: 7,
                generation: 2
            }
        );
        assert_eq!(
            r.shape,
            terobit_v1_abi::ecs::components::collider::COLLIDER_SHAPE_CAPSULE
        );
        assert_eq!(r.size, [0.5, 0.25, 0.0]);
        assert_eq!(r.rotation, [0.0, 1.0, 0.0, 0.0]);
        let plain = request([0.0; 3], &QueryFilter::default());
        assert_eq!(plain.flags, 0);
        assert!(plain.exclude.is_null());
        assert_eq!(QueryFilter::new().sensors(true).sensors(false).flags, 0);
    }

    #[test]
    fn unknown_codes_are_kept() {
        use terobit_v1_abi::ecs::physics::QUERY_HIT_LEN;

        assert_eq!(QueryError::from_code(-99), QueryError::Other(-99));
        assert_eq!(
            QueryError::from_code(QUERY_LIMIT_REACHED),
            QueryError::LimitReached
        );
        assert_eq!(HandleError::from_code(-99), HandleError::Other(-99));
        assert_eq!(HandleError::from_code(HANDLE_STALE), HandleError::Stale);
        assert_eq!(QUERY_HIT_LEN, size_of::<QueryHit>());
    }
}
