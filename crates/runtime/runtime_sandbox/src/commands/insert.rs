//! `INSERT`: payload is a handle, then component records in `SPAWN`'s format.

use snafu::ResultExt;

use crate::commands::{
    plan::{BadComponentsSnafu, Planner, RecordError, Step, split_handle},
    util::decode_components::decode_components,
};

/// Checks an `INSERT` record. The handle must be bound to a live entity, or
/// spawned earlier in the buffer; every component must decode.
pub fn plan(planner: &mut Planner, payload: &[u8]) -> Result<Step, RecordError> {
    let (handle, components) = split_handle(payload)?;
    planner.live(handle)?;
    let components = decode_components(components).context(BadComponentsSnafu)?;
    planner.count_inserts(handle, &components)?;
    Ok(Step::Insert { handle, components })
}
