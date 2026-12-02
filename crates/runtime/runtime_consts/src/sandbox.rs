use core::time::Duration;

use crate::units::MIB;

/// wasm import modules this build of the host provides.
///
/// a module may only import from these, the pack writer and the loader both
/// refuse anything else (tbman v1, "modules"). a new api version adds its
/// module here, and old ones stay as long as games use them
pub const HOST_MODULES: &[&str] = &["terobit_v1"];

/// how often the engine's epoch is incremented; the granularity of every wasm
/// time budget
pub const WASM_EPOCH_TICK: Duration = Duration::from_millis(1);

/// wall-clock budget for one call into one module: each stage call, each frame
/// info write, and instantiation.
///
/// a trap guard, not a frame budget: the deadline is set afresh before every
/// call, so a module running past it is poisoned, however many calls came
/// before it. the physics stages run once per tick, up to
/// `MAX_PHYSICS_TICKS_PER_FRAME` (4) times a frame, so one module can hold a
/// frame for at most 10 calls (4 x 2 physics, pre-render, post-render) of this
/// budget, 12.5 s
pub const WASM_CYCLE_BUDGET: Duration = Duration::from_millis(5000 / 4);

/// wall-clock budget for an instance's main entrypoint
pub const MAIN_WASM_BUDGET: Duration = Duration::from_millis(5000); // instantiate, max 5 seconds

/// converts a time budget into a number of epoch ticks (rounded up, at least
/// 1, at most `u64::MAX`)
#[must_use]
#[allow(clippy::cast_possible_truncation, reason = "clamped to u64::MAX first")]
pub const fn budget_ticks(budget: Duration) -> u64 {
    let tick = WASM_EPOCH_TICK.as_nanos();
    let ticks = budget.as_nanos().div_ceil(tick);
    // saturates: `as` would wrap a huge budget around, possibly to 0, which
    // would interrupt a module immediately
    if ticks == 0 {
        1
    } else if ticks > u64::MAX as u128 {
        u64::MAX
    } else {
        ticks as u64
    }
}

/// epoch ticks for each update cycle
pub const WASM_CYCLE_TICKS: u64 = budget_ticks(WASM_CYCLE_BUDGET);

/// epoch ticks for an instance's main entrypoint
pub const MAIN_WASM_TICKS: u64 = budget_ticks(MAIN_WASM_BUDGET);

/// max memory in bytes for one module
#[allow(
    clippy::cast_possible_truncation,
    reason = "512 MiB fits every usize terobit targets (wasm32 and 64-bit hosts)"
)]
pub const WASM_MEMORY_LIMIT: usize = (512 * MIB) as usize;

/// max live entity handles one module may hold.
///
/// a spawn past this is rejected. 64Ki is far more than one module should need,
/// and caps the host's table at about 1 MiB per module
pub const MAX_MODULE_HANDLES: u32 = 65_536;

/// max read-only handles one module may hold to entities it doesn't own (hits
/// from physics queries).
///
/// they count against [`MAX_MODULE_HANDLES`] too; this keeps a module that
/// never releases them from filling its table with other modules' entities.
///
/// past it, a query still reports the hit, with no handle
pub const MAX_MODULE_FOREIGN_HANDLES: u32 = 8_192;

/// max distinct module mesh shapes, and separately colors, the host keeps a
/// shared asset for.
///
/// past this, each new one gets its own asset that is freed with its entities,
/// so a module can't grow the cache without bound
pub const MAX_CACHED_MODULE_RENDER_ASSETS: usize = 1_024;

/// max rows one mirrored query may hold.
///
/// a module can't own more entities than it has handles, so this matches
/// [`MAX_MODULE_HANDLES`]
pub const MAX_MIRROR_ROWS: u32 = MAX_MODULE_HANDLES;

/// max bytes of handle, component and dirty bit columns all of one module's
/// mirrors may need at once.
///
/// 64 MiB fits a few full size mirrors of every component while keeping a
/// module well inside [`WASM_MEMORY_LIMIT`]
pub const MAX_MODULE_MIRROR_BYTES: u64 = 64 * MIB;

/// max entities one module's structure journal holds between two syncs.
///
/// past this the journal is dropped and every mirror of the module is resynced
/// in full, so a burst of spawns can't grow it without bound
pub const MAX_MIRROR_JOURNAL: usize = 16_384;

/// most contact events queued for one module and not yet written to it.
///
/// each stage writes up to the ABI's per-buffer capacity, so a module that
/// gets more events a tick than that falls behind; past this the newest
/// are dropped and counted. four ticks of the world's
/// `physics::MAX_CONTACT_EVENTS_PER_TICK`, about 192 KiB
pub const MAX_MODULE_CONTACT_NOTICES: u32 = 4_096;

const _: () = assert!(MAX_MODULE_FOREIGN_HANDLES <= MAX_MODULE_HANDLES);

/// physics ticks in a row over `PHYSICS_TICK_BUDGET_MICROS` (on average, see
/// the watchdog) before the sandbox warns which module owns most of the awake
/// bodies and contact pairs.
///
/// half a second at 60 Hz
pub const PHYSICS_WATCHDOG_WARN_TICKS: u32 = 30;

/// physics ticks in a row over budget before the sandbox poisons the module
/// that owns most of the awake bodies and contact pairs and removes its
/// physics.
///
/// three seconds at 60 Hz: long past a burst, so a scene that is briefly slow
/// (a pile settling) never trips it
pub const PHYSICS_WATCHDOG_POISON_TICKS: u32 = 180;

/// how much of the awake bodies and contact pairs a module must own to be
/// blamed for a slow tick, in percent. a module under it shares the cost
/// with others, and the watchdog only warns
pub const PHYSICS_WATCHDOG_BLAME_PERCENT: u32 = 50;
