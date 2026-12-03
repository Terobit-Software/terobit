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

/// wall-clock budget for one call into one module: each stage call and
/// instantiation.
///
/// a trap guard, not a frame budget: the deadline is set afresh before every
/// call, so a module running past it is poisoned, however many calls came
/// before it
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
