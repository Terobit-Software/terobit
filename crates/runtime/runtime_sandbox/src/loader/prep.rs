use runtime_consts::sandbox::{MAIN_WASM_TICKS, WASM_CYCLE_TICKS};
use snafu::{ResultExt, Snafu};
use terobit_v1_abi::endpoints;

use crate::HostState;

#[derive(Debug, Snafu)]
pub enum InstancePrepError {
    /// no main entrypoint `endpoints::MAIN_ENTRYPOINT`
    #[snafu(display("no main entrypoint `{}`", endpoints::MAIN_ENTRYPOINT))]
    NoMainEntryPoint {
        /// the error underneath
        source: wasmtime::Error,
    },

    /// main entrypoint failed
    #[snafu(display("main entrypoint failed"))]
    MainFailed {
        /// the error underneath
        source: wasmtime::Error,
    },
}

/// runs a new instance's main entrypoint under the main budget
///
/// # Errors
///
/// Returns an `InstancePrepError` if an export it needs is missing or fails.
pub fn prep_instance(
    instance: &wasmtime::Instance,
    store: &mut wasmtime::Store<HostState>,
) -> Result<(), InstancePrepError> {
    // --- INIT --- //
    let main_entrypoint = instance
        .get_typed_func::<(), ()>(&mut *store, endpoints::MAIN_ENTRYPOINT)
        .context(NoMainEntryPointSnafu {})?;

    // --- DEADLINE --- //
    store.set_epoch_deadline(MAIN_WASM_TICKS);

    // --- CALL --- //
    let main_result = main_entrypoint
        .call(&mut *store, ())
        .context(MainFailedSnafu {});

    // --- RESET --- //
    // drop back to the per-cycle budget so the longer main deadline doesn't
    // carry over, even if main failed
    store.set_epoch_deadline(WASM_CYCLE_TICKS);

    main_result
}
