use crate::{
    commands::{GuestCommand, util::decode_components::insert_components},
    handles::{HandleError, HandleTable},
};
use bevy::{ecs::entity::Entity, prelude::Commands};
use snafu::{OptionExt, ResultExt, Snafu};
use terobit_v1_abi::handles::{HANDLE_LEN, Handle};

/// A spawn record that was rejected. Nothing was spawned.
#[derive(Debug, Snafu)]
pub enum SpawnCommandError {
    #[snafu(display("spawn payload is {len} bytes, too short to hold a {HANDLE_LEN} byte handle"))]
    MissingHandle { len: usize },

    #[snafu(display("spawn names handle {{ slot: {slot}, generation: {generation} }}"))]
    BadHandle {
        slot: u32,
        generation: u32,
        source: HandleError,
    },
}

/// Spawns the entity in a `SPAWN` record and binds it to the record's handle.
/// Components that fail to decode are logged and skipped; the entity stays.
pub fn command(
    commands: &mut Commands,
    handles: &mut HandleTable,
    command: &GuestCommand,
) -> Result<Entity, SpawnCommandError> {
    let (handle, components) =
        command
            .payload
            .split_first_chunk::<HANDLE_LEN>()
            .context(MissingHandleSnafu {
                len: command.payload.len(),
            })?;
    let handle = Handle::from_le_bytes(*handle);

    let entity = handles
        .bind_with(handle, || commands.spawn_empty().id())
        .context(BadHandleSnafu {
            slot: handle.slot,
            generation: handle.generation,
        })?;

    if let Err(e) = insert_components(&mut commands.entity(entity), components) {
        tracing::error!(
            "Failed to decode spawn components: {}",
            snafu::Report::from_error(&e)
        );
    }

    Ok(entity)
}
