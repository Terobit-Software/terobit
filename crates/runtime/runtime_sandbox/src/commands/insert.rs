use crate::{
    commands::{GuestCommand, util::decode_components::insert_components},
    handles::{HandleError, HandleTable},
};
use bevy::{
    ecs::{entity::Entity, world::World},
    prelude::Commands,
};
use snafu::{OptionExt, ResultExt, Snafu};
use terobit_v1_abi::handles::{HANDLE_LEN, Handle};

/// An insert record that was rejected. Nothing was inserted.
#[derive(Debug, Snafu)]
pub enum InsertCommandError {
    #[snafu(display(
        "insert payload is {len} bytes, too short to hold a {HANDLE_LEN} byte handle"
    ))]
    MissingHandle { len: usize },

    #[snafu(display("insert names handle {{ slot: {slot}, generation: {generation} }}"))]
    BadHandle {
        slot: u32,
        generation: u32,
        source: HandleError,
    },
}

/// Inserts the components in an `INSERT` record onto the entity bound to its
/// handle. Components that fail to decode are logged and skipped, like a
/// spawn's. If the entity is gone by the time the insert runs, that is logged
/// at debug and nothing is inserted.
pub fn command(
    commands: &mut Commands,
    handles: &mut HandleTable,
    command: &GuestCommand,
) -> Result<Entity, InsertCommandError> {
    let (handle, components) =
        command
            .payload
            .split_first_chunk::<HANDLE_LEN>()
            .context(MissingHandleSnafu {
                len: command.payload.len(),
            })?;
    let handle = Handle::from_le_bytes(*handle);

    let entity = handles.bound(handle).context(BadHandleSnafu {
        slot: handle.slot,
        generation: handle.generation,
    })?;

    commands.queue(move |world: &mut World| {
        if world.get_entity(entity).is_err() {
            tracing::debug!(
                "Guest inserted onto handle {{ slot: {}, generation: {} }}, but its entity is gone, nothing was inserted",
                handle.slot,
                handle.generation
            );
        }
    });

    if let Err(e) = insert_components(&mut commands.entity(entity), components) {
        tracing::error!(
            "Failed to decode insert components: {}",
            snafu::Report::from_error(&e)
        );
    }

    Ok(entity)
}
