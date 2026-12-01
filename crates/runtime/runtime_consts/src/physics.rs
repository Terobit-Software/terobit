//! physics limits and defaults, see docs/PHYSICS.md.
//!
//! the tick rate and gravity bounds are checked when a manifest is loaded and
//! again when a pack's manifest is decoded, so changing one changes which packs
//! open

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

/// most physics ticks run in one frame.
///
/// after a stall the fixed clock owes many ticks; running them all would make
/// the next frame slower still (the spiral of death), so the rest are dropped
/// and the simulation slows down instead
pub const MAX_PHYSICS_TICKS_PER_FRAME: u32 = 4;

/// gravity in m/s² when a realm sets none: earth's, pointing down -Y, the
/// engine's up axis
pub const DEFAULT_GRAVITY: [f32; 3] = [0.0, -9.81, 0.0];

/// strongest gravity a realm may ask for, as a magnitude in m/s².
///
/// about 10 g: enough for any stylized game, while bodies falling for a few
/// seconds still stay far below the speeds where f32 positions and the solver
/// break down
pub const MAX_GRAVITY: f32 = 100.0;

/// most rigid bodies one module may own.
///
/// 1,024 awake bodies packed so each touches its neighbours (about 13 contact
/// pairs a body, the densest a scene gets without overlapping) step in about 6
/// ms on the reference machine, under [`PHYSICS_TICK_BUDGET_MICROS`]; 4,096
/// took 31 ms. well under [`MAX_MODULE_HANDLES`], since a body is an entity
pub const MAX_MODULE_BODIES: u32 = 1_024;

/// most colliders one module may own. twice the body cap: a body has at most
/// one collider (on its own entity), so the rest are fixed colliders, which
/// never pair with each other
pub const MAX_MODULE_COLLIDERS: u32 = 2_048;

/// most rigid bodies all modules together may own.
///
/// each module's cap alone doesn't bound the world: four modules at their caps
/// are the most the host keeps in memory; past this a spawn or insert is
/// refused like one past the module's cap. host bodies don't count
pub const MAX_WORLD_MODULE_BODIES: u32 = 4 * MAX_MODULE_BODIES;

/// most colliders all modules together may own, like
/// [`MAX_WORLD_MODULE_BODIES`]
pub const MAX_WORLD_MODULE_COLLIDERS: u32 = 4 * MAX_MODULE_COLLIDERS;

/// most contact or sensor pairs one collider is charged for in one tick.
///
/// a pair is charged to the smaller of its two colliders (by bounding sphere),
/// and to both when they are the same size, so a floor under a thousand boxes
/// is charged nothing and each box one. a box packed among equal boxes touches
/// 26 (faces, edges and corners), so 32 is never reached without overlapping. a
/// collider on an awake body counted past it before the step, or charged past
/// it by the pairs rapier kept after the step, is removed from physics: a pile
/// of overlapping bodies costs rapier a contact pair for every two of them, so
/// 1,024 in one place took 4 s and 2.4 GB in one step
pub const MAX_COLLIDER_PAIRS: u32 = 32;

/// farthest from the origin any body or collider may be, in meters, along each
/// axis.
///
/// f32 still resolves about 8 mm at 100 km. a pose past it, from a `Transform`
/// or from the solver, is never handed to rapier or written back: the body is
/// removed from physics instead
pub const MAX_POSITION: f32 = 100_000.0;

/// how long one physics tick (`SyncIn`, the step and `SyncOut`) may take, in
/// microseconds: half a 60 Hz frame, leaving the rest for modules and
/// rendering. the sandbox's watchdog compares each tick against it
pub const PHYSICS_TICK_BUDGET_MICROS: u32 = 8_000;

/// smallest radius, half extent or half height a collider shape may have, in
/// meters. 1 cm: smaller shapes fall below the solver's contact tolerances and
/// jitter or tunnel
pub const MIN_SHAPE_SIZE: f32 = 0.01;

/// largest radius, half extent or half height a collider shape may have, in
/// meters.
///
/// 1 km: f32 keeps sub-millimeter precision at that distance, and one huge
/// shape can't overlap everything in the broad phase
pub const MAX_SHAPE_SIZE: f32 = 1_000.0;

/// longest ray or shape cast a query may ask for, in meters. 10 km is past
/// any scene that keeps f32 precision, and bounds how much of the broad phase
/// one query can walk
pub const MAX_RAY_LENGTH: f32 = 10_000.0;

/// most hits one raycast, shape cast or overlap query returns. the host
/// writes hits into guest memory, so this bounds one call's copy
pub const MAX_QUERY_HITS: u32 = 256;

/// most physics queries (raycasts, shape casts, overlaps) one module may make
/// in one stage call, `main` included.
///
/// one query walks the broad phase and can return `MAX_QUERY_HITS` hits, so
/// this bounds a stage to a few ms of queries. past it, calls return an error
/// until the next stage
pub const MAX_PHYSICS_QUERIES_PER_STAGE: u32 = 1_024;

/// most colliders one module's physics queries may reach in one stage call, all
/// queries together.
///
/// a query reaches every collider whose bounding box its ray or shape crosses,
/// hit or not, filtered out or not: that is what rapier tests. a `raycast_all`
/// or `overlap` through a crowded scene can reach thousands, and 1,024 of them
/// through a line of 3,072 colliders took 200 to 360 ms; 16,384 is about 2 ms.
/// the query that passes it fails, and so does every later one in the stage
pub const MAX_PHYSICS_QUERY_COLLIDERS_PER_STAGE: u32 = 16_384;

/// most contact and sensor events physics keeps from one tick, across the whole
/// world.
///
/// only colliders that ask for events make them, and a settled pile makes none
/// (resting contacts don't start or stop), so this is only reached by a burst.
/// the rest are dropped (stops are kept first) and counted, so a pile of
/// touching bodies can't make the host route without bound
pub const MAX_CONTACT_EVENTS_PER_TICK: u32 = 1_024;

/// largest gravity scale a body may have, either way.
///
/// a body's gravity is the realm's times this, so 10 keeps it under 10 x
/// `MAX_GRAVITY`, where falling bodies still stay within f32 and solver range.
/// negative scales make a body fall up, which is allowed
pub const MAX_GRAVITY_SCALE: f32 = 10.0;

/// largest linear or angular damping a body may have. rapier divides
/// velocity by `1 + dt * damping` every tick, so at 100 a body stops within a
/// few ticks; more only makes the solver work against itself
pub const MAX_DAMPING: f32 = 100.0;

/// smallest collider density, in kg/m³. with the smallest shape this is still
/// a mass rapier can invert, and zero density would give a body no mass
pub const MIN_DENSITY: f32 = 0.001;

/// largest collider density, in kg/m³. about 4 x osmium. with the largest
/// shape the mass and inertia stay well inside f32
pub const MAX_DENSITY: f32 = 100_000.0;

/// collider density when none is set, in kg/m³. rapier's own default, so the
/// spike's numbers apply
pub const DEFAULT_DENSITY: f32 = 1.0;

/// largest friction coefficient. rubber on concrete is about 1; past 10 every
/// surface already grips completely
pub const MAX_FRICTION: f32 = 10.0;

/// friction coefficient when none is set. rapier's own default
pub const DEFAULT_FRICTION: f32 = 0.5;

/// largest restitution (bounciness). 1 keeps all the energy of an impact;
/// more would add energy on every bounce, so stacked bodies could explode
pub const MAX_RESTITUTION: f32 = 1.0;

/// fastest a body may move, in m/s, as a magnitude.
///
/// about three times the speed of sound: past that a body crosses a 1 m shape
/// in under a tick even at `MAX_TICK_RATE`, and only CCD keeps it from
/// tunnelling. a `Velocity` above it is rejected, and physics clamps any body
/// that gets faster
pub const MAX_LINEAR_SPEED: f32 = 1_000.0;

/// fastest a body may spin, in rad/s, as a magnitude. about 160 turns a
/// second; past that a tick turns a body several times over and contacts
/// stop making sense. rejected and clamped like [`MAX_LINEAR_SPEED`]
pub const MAX_ANGULAR_SPEED: f32 = 1_000.0;

/// largest force (N) or torque (N·m) a module may apply, as a magnitude.
///
/// enough to throw a 1 t body to [`MAX_LINEAR_SPEED`] in a single tick, and
/// small enough that thousands of them summed stay far from f32's range
pub const MAX_FORCE: f32 = 1.0e9;

/// largest impulse (N·s) or angular impulse (N·m·s) a module may apply, as a
/// magnitude. an impulse is a force over one tick, so this is [`MAX_FORCE`]
/// for one tick at the slowest rate
#[allow(
    clippy::cast_precision_loss,
    reason = "a tick rate is a small integer, exact in f32"
)]
pub const MAX_IMPULSE: f32 = MAX_FORCE / MIN_TICK_RATE as f32;

const _: () = assert!(MAX_MODULE_BODIES <= MAX_MODULE_HANDLES);
const _: () = assert!(MAX_MODULE_BODIES <= MAX_WORLD_MODULE_BODIES);
const _: () = assert!(MAX_MODULE_COLLIDERS <= MAX_WORLD_MODULE_COLLIDERS);
const _: () = assert!(MAX_SHAPE_SIZE * 2.0 < MAX_POSITION);
const _: () = assert!(MAX_MODULE_COLLIDERS <= MAX_MODULE_HANDLES);
