//! Physics queries: raycasts, shape casts and overlaps against every
//! collider in the world, the module's own and everyone else's.
//!
//! The GUEST fills a [`QueryRequest`] and passes it, with an output buffer of
//! [`QueryHit`]s, to one of the query crosspoints
//! (see [`crate::crosspoints::physics`]). Each returns how many hits it wrote,
//! or a negative `QUERY_*` code. Nothing is written unless the call succeeds.
//!
//! A hit on the module's own entity carries its normal handle. A hit on an
//! entity it doesn't own (another module's, or the HOST's) carries a
//! read-only handle with [`HIT_FOREIGN`] set: the module can read its
//! components with [`handle_get`](crate::crosspoints::handles::handle_get),
//! but any command or write through it is rejected. The same entity always
//! comes back with the same handle, until it despawns (the module gets a
//! despawn notice) or the module releases it with
//! [`handle_release`](crate::crosspoints::handles::handle_release).
//!
//! A query sees the world as the last physics tick left it: in pre-physics,
//! the end of the previous tick, so this stage's own spawns and moves aren't
//! in it yet; in post-physics, this tick's result; in the render stages, the
//! last tick.

use crate::handles::Handle;

/// What to query, read by the HOST. One layout for every query; fields a
/// query doesn't use are ignored.
///
/// | offset | bytes      | field          | used by                         |
/// |--------|------------|----------------|---------------------------------|
/// | 0      | `[f32; 3]` | `position`     | all: the ray origin, or the shape's position |
/// | 12     | `[f32; 4]` | `rotation`     | shape cast, overlap: `[x, y, z, w]`, normalized by the HOST |
/// | 28     | `[f32; 3]` | `direction`    | ray, shape cast: normalized by the HOST, not zero |
/// | 40     | `f32`      | `max_distance` | ray, shape cast: 0 to `MAX_RAY_LENGTH` (10,000) m |
/// | 44     | `u32` (LE) | `shape`        | shape cast, overlap: a `COLLIDER_SHAPE_*` |
/// | 48     | `[f32; 3]` | `size`         | shape cast, overlap: as in [`Collider`](crate::ecs::components::collider::Collider), unused parts 0 |
/// | 60     | `u32` (LE) | `memberships`  | all: the query's collision groups |
/// | 64     | `u32` (LE) | `filter`       | all: the groups it hits |
/// | 68     | `u32` (LE) | `flags`        | all: `QUERY_FLAG_*` bits, no others |
/// | 72     | `Handle`   | `exclude`      | all, with [`QUERY_FLAG_EXCLUDE`]: an owned or read-only handle whose entity is never hit |
///
/// [`QUERY_REQUEST_LEN`] bytes (80), no padding. A query hits a collider when
/// the collider's memberships share a bit with `filter` and its filter shares
/// a bit with `memberships`, the test colliders use with each other. Every
/// float must be finite, or the HOST returns [`QUERY_BAD_REQUEST`].
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct QueryRequest {
    /// where the ray starts or the shape is, in world space
    pub position: [f32; 3],
    /// the shape's rotation as a quaternion, x, y, z, w
    pub rotation: [f32; 4],
    /// the direction of a ray or cast
    pub direction: [f32; 3],
    /// how far a ray or cast goes, in meters
    pub max_distance: f32,
    /// the shape of a cast or overlap, as in a collider
    pub shape: u32,
    /// the shape's sizes, as in a collider; unused parts 0
    pub size: [f32; 3],
    /// the query's collision groups
    pub memberships: u32,
    /// the collision groups it hits
    pub filter: u32,
    /// `QUERY_FLAG_*` bits
    pub flags: u32,
    /// with [`QUERY_FLAG_EXCLUDE`], an entity never hit
    pub exclude: Handle,
}

/// Byte length of [`QueryRequest`].
pub const QUERY_REQUEST_LEN: usize = core::mem::size_of::<QueryRequest>();
const _: () = assert!(QUERY_REQUEST_LEN == 80);

/// Sensors are hit too. Without it they're skipped.
pub const QUERY_FLAG_SENSORS: u32 = 1 << 0;
/// For rays: one starting inside a shape hits its surface on the way out,
/// instead of hitting it at distance 0.
pub const QUERY_FLAG_HOLLOW: u32 = 1 << 1;
/// `exclude` names an entity never to hit, e.g. the shooter.
pub const QUERY_FLAG_EXCLUDE: u32 = 1 << 2;
/// Every `QUERY_FLAG_*` bit.
pub const QUERY_FLAG_ALL: u32 = (1 << 3) - 1;

/// One thing a query hit, written by the HOST.
///
/// | offset | bytes      | field      |                                         |
/// |--------|------------|------------|-----------------------------------------|
/// | 0      | `Handle`   | `handle`   | the hit entity, or [`NULL_HANDLE`](crate::handles::NULL_HANDLE) with [`HIT_HANDLE_REFUSED`] |
/// | 8      | `u32` (LE) | `flags`    | `HIT_*` bits                            |
/// | 12     | `[f32; 3]` | `point`    | where it was hit, world space; an overlap gives the hit collider's center |
/// | 24     | `[f32; 3]` | `normal`   | outward surface normal, world space; zero for overlaps and for hits at distance 0 |
/// | 36     | `f32`      | `distance` | meters along the ray or cast; 0 for overlaps |
///
/// [`QUERY_HIT_LEN`] bytes (40), no padding. Hits come nearest first, ties
/// in the order the entities were spawned.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct QueryHit {
    /// the entity hit
    pub handle: Handle,
    /// `HIT_*` bits
    pub flags: u32,
    /// where it was hit, in world space; an overlap gives the collider's center
    pub point: [f32; 3],
    /// the outward surface normal, in world space; zero for overlaps and hits
    /// at distance 0
    pub normal: [f32; 3],
    /// meters along the ray or cast; 0 for overlaps
    pub distance: f32,
}

/// Byte length of [`QueryHit`].
pub const QUERY_HIT_LEN: usize = core::mem::size_of::<QueryHit>();
const _: () = assert!(QUERY_HIT_LEN == 40);

/// The module doesn't own the hit entity: `handle` is read-only.
pub const HIT_FOREIGN: u32 = 1 << 0;
/// The module already holds `MAX_MODULE_FOREIGN_HANDLES` (8,192) read-only
/// handles, or its whole handle budget, so this hit has no handle: `handle`
/// is [`NULL_HANDLE`](crate::handles::NULL_HANDLE). Release some to get them
/// again.
pub const HIT_HANDLE_REFUSED: u32 = 1 << 1;

/// Most hits one query returns; past it the nearest are kept.
pub const MAX_QUERY_HITS: u32 = 256;
/// Most queries one module may make in one stage call, `main` included.
pub const MAX_PHYSICS_QUERIES_PER_STAGE: u32 = 1_024;
/// Longest ray or shape cast, in meters.
pub const MAX_RAY_LENGTH: f32 = 10_000.0;

/// The request or the output buffer is outside guest memory, or a length is
/// negative.
pub const QUERY_OUT_OF_BOUNDS: i32 = -1;
/// The request has a value the HOST refuses
///
/// not finite, a zero direction or rotation, a distance out of range, an
/// unknown shape, a bad shape size, a non-zero unused size, an unknown flag, or
/// an exclude handle that names no entity.
pub const QUERY_BAD_REQUEST: i32 = -2;
/// The output buffer can't hold even one [`QueryHit`].
pub const QUERY_BUFFER_TOO_SMALL: i32 = -3;
/// The module already made [`MAX_PHYSICS_QUERIES_PER_STAGE`] queries this stage
///
/// or its queries this stage reached more than 16,384 colliders (every collider
/// whose bounding box a ray or shape crosses counts, hit or not).
///
/// Calls fail until the next stage.
pub const QUERY_LIMIT_REACHED: i32 = -4;
/// There is no physics in this runtime, or the call came from outside a
/// stage.
pub const QUERY_UNAVAILABLE: i32 = -5;
