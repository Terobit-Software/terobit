//! `DESPAWN`: payload is exactly one handle.

use snafu::ensure;
use terobit_v1_abi::handles::HANDLE_LEN;

use crate::commands::plan::{split_handle, Planner, RecordError, Step, WrongLengthSnafu};

/// Checks a `DESPAWN` record. The handle must be bound, or spawned earlier in
/// the buffer.
pub fn plan(planner: &mut Planner, payload: &[u8]) -> Result<Step, RecordError> {
    ensure!(
        payload.len() == HANDLE_LEN,
        WrongLengthSnafu { len: payload.len() }
    );
    let (handle, _) = split_handle(payload)?;
    planner.despawn(handle)?;
    Ok(Step::Despawn { handle })
}
