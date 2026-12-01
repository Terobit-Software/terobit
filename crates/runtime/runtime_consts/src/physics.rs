//! physics limits and defaults, see docs/PHYSICS.md. the tick rate and
//! gravity bounds are checked when a manifest is loaded and again when a
//! pack's manifest is decoded, so changing one changes which packs open

use crate::sandbox::MAX_MODULE_HANDLES;

/// physics ticks per second when a realm's `manifest.toml` sets none. 60 Hz
/// matches most displays, and the spike stepped 1,000 bodies at well under
/// 1 ms a tick on it
pub const DEFAULT_TICK_RATE: u32 = 60;

/// slowest tick rate a realm may ask for. below 10 Hz a tick is 100 ms, long
/// enough for ordinary speeds to pass through thin colliders and for contacts
/// to visibly jitter
pub const MIN_TICK_RATE: u32 = 10;

/// fastest tick rate a realm may ask for. physics cost grows linearly with the
/// rate, and a server runs every realm's ticks, so 240 Hz (4x the default)
/// is the most a realm may spend
pub const MAX_TICK_RATE: u32 = 240;

/// most physics ticks run in one frame. after a stall the fixed clock owes
/// many ticks; running them all would make the next frame slower still
/// (the spiral of death), so the rest are dropped and the simulation slows
/// down instead
pub const MAX_PHYSICS_TICKS_PER_FRAME: u32 = 4;

/// gravity in m/s² when a realm sets none: earth's, pointing down -Y, the
/// engine's up axis
pub const DEFAULT_GRAVITY: [f32; 3] = [0.0, -9.81, 0.0];

/// strongest gravity a realm may ask for, as a magnitude in m/s². about 10 g:
/// enough for any stylized game, while bodies falling for a few seconds still
/// stay far below the speeds where f32 positions and the solver break down
pub const MAX_GRAVITY: f32 = 100.0;

/// most rigid bodies one module may own. the spike's 1,000 awake bodies took
/// about 1 ms a tick, so 4,096 keeps one module's worst case to a few ms at
/// the default rate. well under [`MAX_MODULE_HANDLES`], since a body is an
/// entity
pub const MAX_MODULE_BODIES: u32 = 4_096;

/// most colliders one module may own. twice the body cap, so a body can be
/// built from a few shapes, and static colliders need no body at all
pub const MAX_MODULE_COLLIDERS: u32 = 8_192;

/// smallest radius, half extent or half height a collider shape may have, in
/// meters. 1 cm: smaller shapes fall below the solver's contact tolerances and
/// jitter or tunnel
pub const MIN_SHAPE_SIZE: f32 = 0.01;

/// largest radius, half extent or half height a collider shape may have, in
/// meters. 1 km: f32 keeps sub-millimeter precision at that distance, and one
/// huge shape can't overlap everything in the broad phase
pub const MAX_SHAPE_SIZE: f32 = 1_000.0;

/// longest ray or shape cast a query may ask for, in meters. 10 km is past
/// any scene that keeps f32 precision, and bounds how much of the broad phase
/// one query can walk
pub const MAX_RAY_LENGTH: f32 = 10_000.0;

/// most hits one raycast, shape cast or overlap query returns. the host
/// writes hits into guest memory, so this bounds one call's copy
pub const MAX_QUERY_HITS: u32 = 256;

/// most contact notices one module is sent per physics tick. like despawn
/// notices, the rest are dropped and counted, so a pile of touching bodies
/// can't make the host write without bound
pub const MAX_CONTACT_EVENTS_PER_TICK: u32 = 1_024;

const _: () = assert!(MAX_MODULE_BODIES <= MAX_MODULE_HANDLES);
const _: () = assert!(MAX_MODULE_COLLIDERS <= MAX_MODULE_HANDLES);
