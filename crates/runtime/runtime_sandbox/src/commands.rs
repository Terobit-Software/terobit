//! Host side of the guest command buffer (see `terobit_v1_abi::commands`).
//!
//! Every buffer is all or nothing. `apply_buffer` plans the whole buffer
//! (see `plan`) without touching the world; only if every record checks out
//! are the steps applied. Either way the guest gets a [`CommandStatus`].

use bevy::ecs::world::World;
use snafu::{ensure, OptionExt, ResultExt, Snafu};
use terobit_v1_abi::{
    commands::{
        CommandStatus, Opcode, COMMAND_STATUS_LEN, DESPAWN, HEADER_LEN, INSERT,
        MAX_COMMAND_BUFFER_SIZE, NO_RECORD, REMOVE, SPAWN, STATUS_MALFORMED_BUFFER,
    },
    endpoints,
    handles::{Handle, HANDLE_LEN},
};

use crate::{
    owned::{drain_despawns, notice_gone},
    HostState,
};

pub(crate) mod despawn;
pub(crate) mod insert;
pub(crate) mod plan;
pub(crate) mod remove;
pub(crate) mod spawn;
pub(crate) mod util;

use plan::{Planner, RecordError, Step};

use crate::handles::SlotState;

/// One record read out of a guest's command buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestCommand {
    /// what kind of command it is
    pub opcode: Opcode,
    /// the command's encoded arguments
    pub payload: Vec<u8>,
}

/// A command buffer split into records.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ParsedBuffer {
    /// Every record that fit, in order.
    pub records: Vec<GuestCommand>,
    /// Index of the first record that didn't fit, or [`NO_RECORD`] if the
    /// buffer couldn't be read at all. `None` if the whole buffer parsed.
    pub malformed_at: Option<u32>,
}

impl ParsedBuffer {
    /// A buffer that couldn't be read at all.
    #[must_use]
    pub const fn unreadable() -> Self {
        Self {
            records: Vec::new(),
            malformed_at: Some(NO_RECORD),
        }
    }
}

impl From<Vec<GuestCommand>> for ParsedBuffer {
    fn from(records: Vec<GuestCommand>) -> Self {
        Self {
            records,
            malformed_at: None,
        }
    }
}

/// a guest's command buffer that couldn't be read or applied
#[derive(Debug, Snafu)]
pub enum ReadCommandsError {
    /// guest is missing command buffer export `name`
    #[snafu(display("guest is missing command buffer export `{}`", name))]
    MissingExport {
        /// the name involved
        name: &'static str,
        /// the error underneath
        source: wasmtime::Error,
    },

    /// guest command buffer export `name` failed
    #[snafu(display("guest command buffer export `{}` failed", name))]
    ExportFailed {
        /// the name involved
        name: &'static str,
        /// the error underneath
        source: wasmtime::Error,
    },

    /// guest has no exported `memory`
    #[snafu(display("guest has no exported `memory`"))]
    NoMemory,

    /// command buffer `start`..`end` is out of guest memory bounds
    #[snafu(display("command buffer {start}..{end} is out of guest memory bounds"))]
    OutOfBounds {
        /// start of the range, in bytes
        start: usize,
        /// end of the range, in bytes
        end: usize,
    },

    /// malformed command record `record` at byte `offset`
    #[snafu(display("malformed command record {record} at byte {offset}"))]
    Malformed {
        /// index of the command record
        record: usize,
        /// offset in bytes
        offset: usize,
    },

    /// command buffer too large, size is `size` bytes and the max is `max`
    /// bytes
    #[snafu(display("command buffer too large, size is {size} bytes and the max is {max} bytes"))]
    TooLarge {
        /// size in bytes
        size: usize,
        /// the largest allowed
        max: usize,
    },
}

/// Reads `instance`'s command buffer, parses it into records, then clears it
/// so the same commands are not read again next cycle.
///
/// Once the pointer and length are read the buffer is cleared even if it is
/// malformed: a rejected buffer is dropped, and the guest learns why from its
/// [`CommandStatus`]. A buffer of [`MAX_COMMAND_BUFFER_SIZE`] or more is an
/// error the caller poisons the module for.
///
/// # Errors
///
/// Returns a [`ReadCommandsError`] saying what failed.
pub fn read_commands(
    instance: &wasmtime::Instance,
    store: &mut wasmtime::Store<HostState>,
) -> Result<ParsedBuffer, ReadCommandsError> {
    let ptr = call_i32(instance, store, endpoints::COMMANDS_PTR_ENDPOINT)?;
    let len = call_i32(instance, store, endpoints::COMMANDS_LEN_ENDPOINT)?;

    if len == 0 {
        return Ok(ParsedBuffer::default());
    }

    ensure!(
        len.cast_unsigned() < MAX_COMMAND_BUFFER_SIZE,
        TooLargeSnafu {
            size: len.cast_unsigned() as usize,
            max: MAX_COMMAND_BUFFER_SIZE as usize,
        }
    );

    let parsed = instance.get_memory(&mut *store, "memory").map_or_else(
        || {
            tracing::error!("guest has a command buffer but no exported `memory`, dropping it");
            ParsedBuffer::unreadable()
        },
        |memory| parse_from_memory(memory.data(&*store), ptr, len),
    );

    let clear = instance
        .get_typed_func::<(), ()>(&mut *store, endpoints::COMMANDS_CLEAR_ENDPOINT)
        .context(MissingExportSnafu {
            name: endpoints::COMMANDS_CLEAR_ENDPOINT,
        })?;
    clear.call(&mut *store, ()).context(ExportFailedSnafu {
        name: endpoints::COMMANDS_CLEAR_ENDPOINT,
    })?;

    Ok(parsed)
}

/// Reads `instance`'s command buffer, applies it all or nothing, and writes the
/// [`CommandStatus`] back to the guest.
///
/// Guests that don't export a command buffer are skipped.
///
/// # Errors
///
/// Returns a [`ReadCommandsError`] saying what failed.
pub fn read_and_apply_commands(
    instance: &wasmtime::Instance,
    store: &mut wasmtime::Store<HostState>,
    world: &mut World,
) -> Result<(), ReadCommandsError> {
    let parsed = match read_commands(instance, store) {
        Ok(parsed) => parsed,
        Err(ReadCommandsError::MissingExport { name, .. }) => {
            tracing::trace!("guest has no `{}`, skipping its command buffer", name);
            return Ok(());
        }
        Err(e @ ReadCommandsError::TooLarge { .. }) => return Err(e),
        Err(e) => {
            tracing::error!(
                "Failed to read guest command buffer: {}",
                snafu::Report::from_error(&e)
            );
            return Ok(());
        }
    };

    let Some(memory) = instance.get_memory(&mut *store, "memory") else {
        return Ok(());
    };
    let status = {
        let (data, state) = memory.data_and_store_mut(&mut *store);
        apply_buffer(world, data, state, &parsed)
    };

    if let Ok(func) =
        instance.get_typed_func::<(), i32>(&mut *store, endpoints::COMMAND_STATUS_PTR_ENDPOINT)
    {
        match func.call(&mut *store, ()) {
            Ok(ptr) => {
                if let Err(e) =
                    write_status(memory.data_mut(&mut *store), ptr.cast_unsigned(), &status)
                {
                    tracing::warn!(
                        "Failed to write the guest's command status, it can't see whether its commands applied: {}",
                        snafu::Report::from_error(&e)
                    );
                }
            }
            Err(e) => tracing::error!(
                "guest command status export `{}` failed: {:?}",
                endpoints::COMMAND_STATUS_PTR_ENDPOINT,
                e
            ),
        }
    } else {
        tracing::trace!(
            "guest has no `{}`, skipping its command status",
            endpoints::COMMAND_STATUS_PTR_ENDPOINT
        );
    }
    Ok(())
}

/// [`apply_buffer`] for a buffer that parsed whole.
#[cfg(test)]
pub(crate) fn sync_and_apply(
    world: &mut World,
    memory: &mut [u8],
    state: &mut HostState,
    guest_commands: &[GuestCommand],
) -> CommandStatus {
    apply_buffer(
        world,
        memory,
        state,
        &ParsedBuffer::from(guest_commands.to_vec()),
    )
}

/// Applies one buffer the same way for a flush, `main` and the end of a stage:
/// sync the pool, plan, apply all or nothing, refill the pool.
///
/// On rejection nothing is applied, every handle a `SPAWN` in the buffer
/// names is freed so the guest's copy goes stale instead of leaking, and the
/// returned status names the failing record.
pub(crate) fn apply_buffer(
    world: &mut World,
    memory: &mut [u8],
    state: &mut HostState,
    parsed: &ParsedBuffer,
) -> CommandStatus {
    let HostState {
        id,
        handles,
        notices,
        queries,
        ..
    } = state;
    let module = *id;
    // the world may change, so no row bound before this may be used after it
    queries.clear_views();

    drain_despawns(world, module, handles, notices);
    if let Err(e) = handles.sync_pool(memory) {
        tracing::warn!(
            "Guest handle pool could not be read before applying commands, spawns naming handles it took since the last refill will be rejected: {}",
            snafu::Report::from_error(&e)
        );
    }

    let mut gone = Vec::new();
    let planned = parsed.malformed_at.map_or_else(
        || {
            let mut planner = Planner::new(handles, world, module);
            let result = plan_records(&mut planner, &parsed.records);
            gone.extend_from_slice(planner.gone());
            result
        },
        |record| {
            Err(CommandStatus {
                code: STATUS_MALFORMED_BUFFER,
                record,
                opcode: 0,
            })
        },
    );

    let status = match planned {
        Ok(steps) => {
            plan::apply(world, module, handles, steps);
            CommandStatus::OK
        }
        Err(status) => {
            release_spawn_handles(handles, &parsed.records);
            for (handle, entity) in gone {
                notice_gone(handles, notices, handle, entity);
            }
            status
        }
    };

    // the apply may have despawned other module entities, e.g. children
    drain_despawns(world, module, handles, notices);
    handles.service_pool(memory);
    status
}

/// Plans every record, stopping at the first that fails.
fn plan_records(
    planner: &mut Planner,
    records: &[GuestCommand],
) -> Result<Vec<Step>, CommandStatus> {
    let mut steps = Vec::with_capacity(records.len());
    for (index, record) in records.iter().enumerate() {
        let step = match record.opcode {
            SPAWN => spawn::plan(planner, &record.payload),
            DESPAWN => despawn::plan(planner, &record.payload),
            INSERT => insert::plan(planner, &record.payload),
            REMOVE => remove::plan(planner, &record.payload),
            opcode => Err(RecordError::UnknownOpcode { opcode }),
        };
        match step {
            Ok(step) => steps.push(step),
            Err(e) => {
                tracing::warn!(
                    "Rejected guest command buffer at record {} (opcode {}), nothing in it was applied: {}",
                    index,
                    record.opcode,
                    snafu::Report::from_error(&e)
                );
                return Err(e.status(index, record.opcode));
            }
        }
    }
    Ok(steps)
}

/// Frees every reserved handle a `SPAWN` in a rejected buffer names, so a
/// handle the guest took for it neither leaks nor comes back from the pool
/// with the same generation.
fn release_spawn_handles(handles: &mut crate::handles::HandleTable, records: &[GuestCommand]) {
    for record in records.iter().filter(|r| r.opcode == SPAWN) {
        let Some((handle, _)) = record.payload.split_first_chunk::<HANDLE_LEN>() else {
            continue;
        };
        let handle = Handle::from_le_bytes(*handle);
        if handles.state(handle) == Some(SlotState::Reserved)
            && let Err(e) = handles.free(handle)
        {
            tracing::error!(
                "Failed to free the handle of a rejected spawn: {}",
                snafu::Report::from_error(&e)
            );
        }
    }
}

/// The guest's command status couldn't be written.
#[derive(Debug, Snafu)]
pub enum WriteStatusError {
    /// command status `start`..`end` is out of guest memory bounds
    /// (`memory_len` bytes)
    #[snafu(display(
        "command status {start}..{end} is out of guest memory bounds ({memory_len} bytes)"
    ))]
    StatusOutOfBounds {
        /// start of the range, in bytes
        start: usize,
        /// end of the range, in bytes
        end: usize,
        /// the guest memory's length in bytes
        memory_len: usize,
    },
}

/// Writes `status` at `ptr` in guest `memory`.
///
/// # Errors
///
/// Returns a [`WriteStatusError`] saying what failed.
pub fn write_status(
    memory: &mut [u8],
    ptr: u32,
    status: &CommandStatus,
) -> Result<(), WriteStatusError> {
    let start = ptr as usize;
    let end = start.saturating_add(COMMAND_STATUS_LEN);
    let memory_len = memory.len();
    let dst = memory.get_mut(start..end).context(StatusOutOfBoundsSnafu {
        start,
        end,
        memory_len,
    })?;
    dst.copy_from_slice(bytemuck::bytes_of(status));
    Ok(())
}

/// Parses the command buffer at `ptr..ptr + len` in guest `memory`. A range
/// outside memory parses as [`ParsedBuffer::unreadable`].
///
/// Shared by [`read_commands`] and the `flush_commands` crosspoint, which is
/// handed `ptr`/`len` directly.
pub fn parse_from_memory(memory: &[u8], ptr: i32, len: i32) -> ParsedBuffer {
    match read_commands_from_memory(memory, ptr, len) {
        Ok(buffer) => parse_prefix(buffer),
        Err(e) => {
            tracing::warn!(
                "Guest command buffer is unreadable, rejecting it: {}",
                snafu::Report::from_error(&e)
            );
            ParsedBuffer::unreadable()
        }
    }
}

/// The bytes at `ptr..ptr + len` in guest `memory`.
///
/// # Errors
///
/// Returns a [`ReadCommandsError`] saying what failed.
pub fn read_commands_from_memory(
    memory: &[u8],
    ptr: i32,
    len: i32,
) -> Result<&[u8], ReadCommandsError> {
    let start = ptr.cast_unsigned() as usize;
    let end = start.saturating_add(len.cast_unsigned() as usize);
    memory
        .get(start..end)
        .context(OutOfBoundsSnafu { start, end })
}

/// Splits a raw command buffer into its records, failing at the first that
/// doesn't fit.
///
/// # Errors
///
/// Returns a [`ReadCommandsError`] saying what failed.
pub fn parse_commands(buffer: &[u8]) -> Result<Vec<GuestCommand>, ReadCommandsError> {
    let (records, error) = split_records(buffer);
    error.map_or_else(|| Ok(records), Err)
}

/// Splits a raw command buffer into the records that fit, noting where it
/// stopped if it didn't reach the end.
#[must_use]
pub fn parse_prefix(buffer: &[u8]) -> ParsedBuffer {
    let (records, error) = split_records(buffer);
    let malformed_at = error.map(|e| match e {
        ReadCommandsError::Malformed { record, .. } => {
            u32::try_from(record).unwrap_or(NO_RECORD - 1)
        }
        _ => NO_RECORD,
    });
    ParsedBuffer {
        records,
        malformed_at,
    }
}

fn split_records(mut buffer: &[u8]) -> (Vec<GuestCommand>, Option<ReadCommandsError>) {
    let total = buffer.len();
    let mut commands = Vec::new();

    while !buffer.is_empty() {
        let offset = total - buffer.len();
        let record = commands.len();

        let Some((header, rest)) = buffer.split_first_chunk::<HEADER_LEN>() else {
            return (commands, Some(MalformedSnafu { record, offset }.build()));
        };
        let opcode = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
        let payload_len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;

        let Some((payload, rest)) = rest.split_at_checked(payload_len) else {
            return (commands, Some(MalformedSnafu { record, offset }.build()));
        };

        commands.push(GuestCommand {
            opcode,
            payload: payload.to_vec(),
        });
        buffer = rest;
    }

    (commands, None)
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
