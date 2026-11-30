//! Host side of the guest command buffer (see `terobit_v1_abi::commands`).

use bevy::ecs::{system::Commands, world::World};

use crate::{HostState, handles::HandleTable};
use snafu::{OptionExt, ResultExt, Snafu};
use terobit_v1_abi::{
    commands::{DESPAWN, HEADER_LEN, INSERT, MAX_COMMAND_BUFFER_SIZE, Opcode, REMOVE, SPAWN},
    endpoints,
};

/// One record read out of a guest's command buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestCommand {
    pub opcode: Opcode,
    pub payload: Vec<u8>,
}

#[derive(Debug, Snafu)]
pub enum ReadCommandsError {
    #[snafu(display("guest is missing command buffer export `{}`", name))]
    MissingExport {
        name: &'static str,
        source: wasmtime::Error,
    },

    #[snafu(display("guest command buffer export `{}` failed", name))]
    ExportFailed {
        name: &'static str,
        source: wasmtime::Error,
    },

    #[snafu(display("guest has no exported `memory`"))]
    NoMemory,

    #[snafu(display("command buffer {start}..{end} is out of guest memory bounds"))]
    OutOfBounds { start: usize, end: usize },

    #[snafu(display("malformed command record at byte {offset}"))]
    Malformed { offset: usize },

    #[snafu(display("command buffer too large, size is {size} bytes and the max is {max} bytes"))]
    TooLarge { size: usize, max: usize },
}

/// Reads `instance`'s command buffer, parses it into records, then clears it
/// so the same commands are not read again next cycle.
///
/// The buffer is only cleared once it has been read and parsed successfully.
pub fn read_commands(
    instance: &wasmtime::Instance,
    store: &mut wasmtime::Store<HostState>,
) -> Result<Vec<GuestCommand>, ReadCommandsError> {
    let ptr = call_i32(instance, store, endpoints::COMMANDS_PTR_ENDPOINT)?;
    let len = call_i32(instance, store, endpoints::COMMANDS_LEN_ENDPOINT)?;

    if len == 0 {
        return Ok(Vec::new());
    }

    if len >= MAX_COMMAND_BUFFER_SIZE as i32 {
        return Err(ReadCommandsError::TooLarge {
            size: len as usize,
            max: MAX_COMMAND_BUFFER_SIZE as usize,
        });
    }

    let memory = instance
        .get_memory(&mut *store, "memory")
        .context(NoMemorySnafu)?;

    let commands = read_commands_from_memory(memory.data(&*store), ptr, len)?;

    let clear = instance
        .get_typed_func::<(), ()>(&mut *store, endpoints::COMMANDS_CLEAR_ENDPOINT)
        .context(MissingExportSnafu {
            name: endpoints::COMMANDS_CLEAR_ENDPOINT,
        })?;
    clear.call(&mut *store, ()).context(ExportFailedSnafu {
        name: endpoints::COMMANDS_CLEAR_ENDPOINT,
    })?;

    Ok(commands)
}

/// Reads `instance`'s command buffer and applies every record to the scene.
///
/// Guests that don't export a command buffer are skipped.
pub fn read_and_apply_commands(
    instance: &wasmtime::Instance,
    store: &mut wasmtime::Store<HostState>,
    world: &mut World,
) -> Result<(), ReadCommandsError> {
    match read_commands(instance, store) {
        Ok(guest_commands) => match instance.get_memory(&mut *store, "memory") {
            Some(memory) => {
                let (data, state) = memory.data_and_store_mut(&mut *store);
                sync_and_apply(world, data, &mut state.handles, &guest_commands);
            }
            None if guest_commands.is_empty() => {}
            None => tracing::error!(
                "guest has {} queued commands but no exported `memory`, dropping them",
                guest_commands.len()
            ),
        },
        Err(ReadCommandsError::MissingExport { name, .. }) => {
            tracing::trace!("guest has no `{}`, skipping its command buffer", name);
        }
        Err(ReadCommandsError::TooLarge { size, max }) => {
            return Err(ReadCommandsError::TooLarge { size, max });
        }
        Err(e) => tracing::error!(
            "Failed to read guest command buffer: {}",
            snafu::Report::from_error(&e)
        ),
    }
    return Ok(());
}

pub(crate) mod despawn;
pub(crate) mod insert;
pub(crate) mod remove;
pub(crate) mod spawn;
pub(crate) mod util;

/// Applies `guest_commands` the same way for a flush and for the end of a
/// stage: sync the pool, apply, flush the world, refill the pool.
pub(crate) fn sync_and_apply(
    world: &mut World,
    memory: &mut [u8],
    handles: &mut HandleTable,
    guest_commands: &[GuestCommand],
) {
    if let Err(e) = handles.sync_pool(memory) {
        tracing::warn!(
            "Guest handle pool could not be read before applying commands, spawns naming handles it took since the last refill will be rejected: {}",
            snafu::Report::from_error(&e)
        );
    }
    apply_commands(&mut world.commands(), handles, guest_commands);
    world.flush();
    handles.service_pool(memory);
}

/// Applies guest command records to the scene.
pub fn apply_commands(
    commands: &mut Commands,
    handles: &mut HandleTable,
    guest_commands: &[GuestCommand],
) {
    for command in guest_commands {
        match command.opcode {
            SPAWN => {
                if let Err(e) = spawn::command(commands, handles, command) {
                    tracing::warn!(
                        "Rejected guest spawn, no entity was created: {}",
                        snafu::Report::from_error(&e)
                    );
                }
            }
            DESPAWN => {
                if let Err(e) = despawn::command(commands, handles, command) {
                    tracing::warn!(
                        "Rejected guest despawn, nothing was despawned: {}",
                        snafu::Report::from_error(&e)
                    );
                }
            }
            INSERT => {
                if let Err(e) = insert::command(commands, handles, command) {
                    tracing::warn!(
                        "Rejected guest insert, nothing was inserted: {}",
                        snafu::Report::from_error(&e)
                    );
                }
            }
            REMOVE => {
                if let Err(e) = remove::command(commands, handles, command) {
                    tracing::warn!(
                        "Rejected guest remove, nothing was removed: {}",
                        snafu::Report::from_error(&e)
                    );
                }
            }
            opcode => tracing::warn!(
                "unknown guest command opcode {} ({} byte payload), skipping",
                opcode,
                command.payload.len()
            ),
        }
    }
}

/// Parses the command buffer at `ptr..ptr + len` in guest `memory`.
///
/// Shared by [`read_commands`] and the `flush_commands` crosspoint, which is
/// handed `ptr`/`len` directly.
pub fn read_commands_from_memory(
    memory: &[u8],
    ptr: i32,
    len: i32,
) -> Result<Vec<GuestCommand>, ReadCommandsError> {
    let start = ptr as u32 as usize;
    let end = start + len as u32 as usize;
    let buffer = memory
        .get(start..end)
        .context(OutOfBoundsSnafu { start, end })?;

    parse_commands(buffer)
}

/// Splits a raw command buffer into its records.
pub fn parse_commands(mut buffer: &[u8]) -> Result<Vec<GuestCommand>, ReadCommandsError> {
    let total = buffer.len();
    let mut commands = Vec::new();

    while !buffer.is_empty() {
        let offset = total - buffer.len();

        let (header, rest) = buffer
            .split_first_chunk::<HEADER_LEN>()
            .context(MalformedSnafu { offset })?;
        let opcode = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
        let payload_len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;

        let (payload, rest) = rest
            .split_at_checked(payload_len)
            .context(MalformedSnafu { offset })?;

        commands.push(GuestCommand {
            opcode,
            payload: payload.to_vec(),
        });
        buffer = rest;
    }

    Ok(commands)
}

fn call_i32(
    instance: &wasmtime::Instance,
    store: &mut wasmtime::Store<HostState>,
    name: &'static str,
) -> Result<i32, ReadCommandsError> {
    instance
        .get_typed_func::<(), i32>(&mut *store, name)
        .context(MissingExportSnafu { name })?
        .call(&mut *store, ())
        .context(ExportFailedSnafu { name })
}
