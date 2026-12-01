//! Host side of the guest frame info buffer (see `terobit_v1_abi::frame_info`).

use std::time::Duration;

use crate::HostState;
use bevy::{
    ecs::system::{Res, ResMut},
    time::{Fixed, Time},
};
use runtime_consts::sandbox::WASM_CYCLE_TICKS;
use snafu::{OptionExt, ResultExt, Snafu};
use terobit_v1_abi::{endpoints, frame_info::FrameInfo};

use crate::{ModuleInstance, RuntimeSandboxResource};

/// frame info that couldn't be written into a guest
#[derive(Debug, Snafu)]
pub enum WriteFrameInfoError {
    /// guest is missing frame info export `endpoints::FRAME_INFO_PTR_ENDPOINT`
    #[snafu(display(
        "guest is missing frame info export `{}`",
        endpoints::FRAME_INFO_PTR_ENDPOINT
    ))]
    MissingExport {
        /// the error underneath
        source: wasmtime::Error,
    },

    /// guest frame info export `endpoints::FRAME_INFO_PTR_ENDPOINT` failed
    #[snafu(display(
        "guest frame info export `{}` failed",
        endpoints::FRAME_INFO_PTR_ENDPOINT
    ))]
    ExportFailed {
        /// the error underneath
        source: wasmtime::Error,
    },

    /// guest has no exported `memory`
    #[snafu(display("guest has no exported `memory`"))]
    NoMemory,

    /// frame info buffer at `ptr` is out of guest memory bounds
    #[snafu(display("frame info buffer at {ptr} is out of guest memory bounds"))]
    OutOfBounds {
        /// the guest pointer involved
        ptr: usize,
        /// the error underneath
        source: wasmtime::MemoryAccessError,
    },
}

/// Writes `info` into `instance`'s frame info buffer.
///
/// # Errors
///
/// Returns a [`WriteFrameInfoError`] saying what failed.
pub fn write_frame_info(
    instance: &wasmtime::Instance,
    store: &mut wasmtime::Store<HostState>,
    info: &FrameInfo,
) -> Result<(), WriteFrameInfoError> {
    let ptr = instance
        .get_typed_func::<(), i32>(&mut *store, endpoints::FRAME_INFO_PTR_ENDPOINT)
        .context(MissingExportSnafu)?
        .call(&mut *store, ())
        .context(ExportFailedSnafu)?
        .cast_unsigned() as usize;

    let memory = instance
        .get_memory(&mut *store, "memory")
        .context(NoMemorySnafu)?;

    memory
        .write(&mut *store, ptr, bytemuck::bytes_of(info))
        .context(OutOfBoundsSnafu { ptr })
}

/// Writes `module`'s cached [`FrameInfo`] into its guest under a fresh epoch
/// deadline, logging anything but a missing export.
pub(crate) fn write_cached(module: &mut ModuleInstance) {
    let ModuleInstance {
        instance,
        store,
        frame_info,
        ..
    } = module;
    // the export runs guest code. without a fresh deadline it would inherit
    // what is left of the last stage's, which a long frame can have used up
    store.set_epoch_deadline(WASM_CYCLE_TICKS);
    match write_frame_info(instance, store, frame_info) {
        Ok(()) => {}
        Err(WriteFrameInfoError::MissingExport { .. }) => {
            tracing::trace!(
                "guest has no `{}`, skipping frame info",
                endpoints::FRAME_INFO_PTR_ENDPOINT
            );
        }
        Err(e) => tracing::error!(
            "Failed to write guest frame info: {}",
            snafu::Report::from_error(&e)
        ),
    }
}

/// This frame's physics ticks, worked out before the fixed loop runs them.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FrameTicks {
    /// Ticks the fixed loop will run this frame.
    pub ticks: u32,
    /// Where the frame is drawn between the last tick and the next, after
    /// those ticks.
    pub overstep_fraction: f32,
    /// Seconds one tick simulates.
    pub fixed_delta_secs: f64,
}

/// What Bevy's fixed loop (`run_fixed_main_schedule`) will do with `delta` of
/// virtual time: it adds it to the overstep, then runs one tick per whole
/// timestep.
///
/// Computed the same way, in whole nanoseconds, so the count is exact.
#[must_use]
pub fn frame_ticks(fixed: &Time<Fixed>, delta: Duration) -> FrameTicks {
    let timestep = fixed.timestep();
    let owed = fixed.overstep().saturating_add(delta);
    // a zero timestep can't be set on `Time<Fixed>`, but never divide by one
    let ticks = owed
        .as_nanos()
        .checked_div(timestep.as_nanos())
        .unwrap_or_default();
    let ran = u32::try_from(ticks).unwrap_or(u32::MAX);
    let left = owed.saturating_sub(timestep.saturating_mul(ran));
    // the same arithmetic as `Time::<Fixed>::overstep_fraction`
    let overstep_fraction = if timestep.is_zero() {
        0.0
    } else {
        left.as_secs_f32() / timestep.as_secs_f32()
    };
    FrameTicks {
        ticks: ran,
        overstep_fraction,
        fixed_delta_secs: timestep.as_secs_f64(),
    }
}

/// Writes this frame's fields into every instance, then advances its frame
/// counter.
///
/// Runs once per frame before the fixed loop, so the first physics tick and
/// every later stage of the frame see them. Without a fixed clock the tick
/// fields stay 0.
pub fn write_frame_fields(
    mut sandbox: ResMut<RuntimeSandboxResource>,
    time: Option<Res<Time>>,
    fixed: Option<Res<Time<Fixed>>>,
) {
    let (delta, elapsed) = time.map_or_default(|time| (time.delta(), time.elapsed()));
    // `Time` is the virtual clock outside the fixed loop, the delta the fixed
    // loop adds
    let ticks = fixed.map_or_default(|fixed| frame_ticks(&fixed, delta));
    for module in sandbox.instances.iter_mut().filter(|s| !s.poisoned) {
        module.frame_info = FrameInfo {
            delta_secs: delta.as_secs_f64(),
            elapsed_secs: elapsed.saturating_sub(module.loaded_at).as_secs_f64(),
            frame: module.frame,
            tick: module.tick,
            fixed_delta_secs: ticks.fixed_delta_secs,
            ticks_this_frame: ticks.ticks,
            overstep_fraction: ticks.overstep_fraction,
        };
        module.frame = module.frame.wrapping_add(1);
        write_cached(module);
    }
}
