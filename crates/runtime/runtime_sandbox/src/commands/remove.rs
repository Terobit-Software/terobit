use crate::{
    commands::{
        GuestCommand,
        util::decode_components::{DecodeComponentsError, decode_ids, remove_components},
    },
    handles::{HandleError, HandleTable},
};
use bevy::{
    ecs::{entity::Entity, world::World},
    prelude::Commands,
};
use snafu::{OptionExt, ResultExt, Snafu};
use terobit_v1_abi::handles::{HANDLE_LEN, Handle};

/// A remove record that was rejected. Nothing was removed.
#[derive(Debug, Snafu)]
pub enum RemoveCommandError {
    #[snafu(display(
        "remove payload is {len} bytes, too short to hold a {HANDLE_LEN} byte handle"
    ))]
    MissingHandle { len: usize },

    #[snafu(display("remove names handle {{ slot: {slot}, generation: {generation} }}"))]
    BadHandle {
        slot: u32,
        generation: u32,
        source: HandleError,
    },

    #[snafu(display(
        "remove for handle {{ slot: {slot}, generation: {generation} }} has a bad id list"
    ))]
    BadIds {
        slot: u32,
        generation: u32,
        source: DecodeComponentsError,
    },
}

/// Removes the component ids in a `REMOVE` record from the entity bound to its
/// handle. If the entity is gone by the time the remove runs, that is logged
/// at debug and nothing happens.
pub fn command(
    commands: &mut Commands,
    handles: &mut HandleTable,
    command: &GuestCommand,
) -> Result<Entity, RemoveCommandError> {
    let (handle, ids) =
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

    // decoded before anything is queued, so a bad list removes nothing
    let ids = decode_ids(ids).context(BadIdsSnafu {
        slot: handle.slot,
        generation: handle.generation,
    })?;

    commands.queue(move |world: &mut World| {
        if world.get_entity(entity).is_err() {
            tracing::debug!(
                "Guest removed from handle {{ slot: {}, generation: {} }}, but its entity is gone, nothing was removed",
                handle.slot,
                handle.generation
            );
        }
    });

    remove_components(&mut commands.entity(entity), &ids);

    Ok(entity)
}
