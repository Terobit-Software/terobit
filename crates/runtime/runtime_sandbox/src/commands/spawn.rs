//! `SPAWN`: payload is a handle taken from the pool, then component records.

use snafu::ResultExt;

use crate::commands::{
    plan::{split_handle, BadComponentsSnafu, Planner, RecordError, Step},
    util::decode_components::decode_components,
};

/// Checks a `SPAWN` record. The handle must be taken from the pool and not
/// bound; every component must decode.
pub fn plan(planner: &mut Planner, payload: &[u8]) -> Result<Step, RecordError> {
    let (handle, components) = split_handle(payload)?;
    planner.spawn(handle)?;
    let components = decode_components(components).context(BadComponentsSnafu)?;
    planner.count_inserts(handle, &components)?;
    Ok(Step::Spawn { handle, components })
}
