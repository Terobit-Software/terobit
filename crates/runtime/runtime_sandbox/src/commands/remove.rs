//! `REMOVE`: payload is a handle, then `u32` (LE) component ids.

use snafu::ResultExt;

use crate::commands::{
    plan::{split_handle, BadComponentsSnafu, Planner, RecordError, Step},
    util::decode_components::decode_ids,
};

/// Checks a `REMOVE` record. The handle must be bound to a live entity, or
/// spawned earlier in the buffer; every id must be known.
pub fn plan(planner: &mut Planner, payload: &[u8]) -> Result<Step, RecordError> {
    let (handle, ids) = split_handle(payload)?;
    planner.live(handle)?;
    let ids = decode_ids(ids).context(BadComponentsSnafu)?;
    planner.count_removes(handle, &ids);
    Ok(Step::Remove { handle, ids })
}
