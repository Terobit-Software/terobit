use crate::{
    commands::GuestCommand,
    handles::{HandleError, HandleTable},
};
use bevy::{
    ecs::{entity::Entity, world::World},
    prelude::Commands,
};
use snafu::{OptionExt, ResultExt, Snafu};
use terobit_v1_abi::handles::{HANDLE_LEN, Handle};

/// A despawn record that was rejected. Nothing was despawned or freed.
#[derive(Debug, Snafu)]
pub enum DespawnCommandError {
    #[snafu(display(
        "despawn payload is {len} bytes, expected exactly a {HANDLE_LEN} byte handle"
    ))]
    WrongLength { len: usize },

    #[snafu(display("despawn names handle {{ slot: {slot}, generation: {generation} }}"))]
    BadHandle {
        slot: u32,
        generation: u32,
        source: HandleError,
    },
}

/// Frees the handle in a `DESPAWN` record and queues its entity's despawn.
///
/// The slot is freed right away, so later records in the same buffer already
/// see the handle as stale. If the entity is gone by the time the despawn
/// runs, that is logged at debug and nothing else happens.
pub fn command(
    commands: &mut Commands,
    handles: &mut HandleTable,
    command: &GuestCommand,
) -> Result<Entity, DespawnCommandError> {
    let bytes: [u8; HANDLE_LEN] =
        command
            .payload
            .as_slice()
            .try_into()
            .ok()
            .context(WrongLengthSnafu {
                len: command.payload.len(),
            })?;
    let handle = Handle::from_le_bytes(bytes);

    let entity = handles.free_bound(handle).context(BadHandleSnafu {
        slot: handle.slot,
        generation: handle.generation,
    })?;

    commands.queue(move |world: &mut World| {
        if let Err(e) = world.try_despawn(entity) {
            tracing::debug!(
                "Guest despawned handle {{ slot: {}, generation: {} }}, but its entity was already gone, the slot is freed anyway: {}",
                handle.slot,
                handle.generation,
                e
            );
        }
    });

    Ok(entity)
}
