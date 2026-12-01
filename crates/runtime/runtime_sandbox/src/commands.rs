//! Host side of the guest command buffer (see `terobit_v1_abi::commands`).
//!
//! Every buffer is all or nothing. `apply_buffer` plans the whole buffer
//! (see `plan`) without touching the world; only if every record checks out
//! are the steps applied. Either way the guest gets a [`CommandStatus`].

use bevy::ecs::world::World;

use crate::{
    HostState,
    owned::{drain_despawns, notice_gone},
};
use snafu::{OptionExt, ResultExt, Snafu, ensure};
use terobit_v1_abi::{
    commands::{
        COMMAND_STATUS_LEN, CommandStatus, DESPAWN, HEADER_LEN, INSERT, MAX_COMMAND_BUFFER_SIZE,
        NO_RECORD, Opcode, REMOVE, SPAWN, STATUS_MALFORMED_BUFFER,
    },
    endpoints,
    handles::{HANDLE_LEN, Handle},
};

pub(crate) mod despawn;
pub(crate) mod insert;
pub(crate) mod plan;
pub(crate) mod remove;
pub(crate) mod spawn;
pub(crate) mod util;

use crate::handles::SlotState;
use plan::{Planner, RecordError, Step};

/// One record read out of a guest's command buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestCommand {
    pub opcode: Opcode,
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
    pub fn unreadable() -> Self {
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

    #[snafu(display("malformed command record {record} at byte {offset}"))]
    Malformed { record: usize, offset: usize },

    #[snafu(display("command buffer too large, size is {size} bytes and the max is {max} bytes"))]
    TooLarge { size: usize, max: usize },
}

/// Reads `instance`'s command buffer, parses it into records, then clears it
/// so the same commands are not read again next cycle.
///
/// Once the pointer and length are read the buffer is cleared even if it is
/// malformed: a rejected buffer is dropped, and the guest learns why from its
/// [`CommandStatus`]. A buffer of [`MAX_COMMAND_BUFFER_SIZE`] or more is an
/// error the caller poisons the module for.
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
        (len as u32) < MAX_COMMAND_BUFFER_SIZE,
        TooLargeSnafu {
            size: len as u32 as usize,
            max: MAX_COMMAND_BUFFER_SIZE as usize,
        }
    );

    let parsed = match instance.get_memory(&mut *store, "memory") {
        Some(memory) => parse_from_memory(memory.data(&*store), ptr, len),
        None => {
            tracing::error!("guest has a command buffer but no exported `memory`, dropping it");
            ParsedBuffer::unreadable()
        }
    };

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

    match instance.get_typed_func::<(), i32>(&mut *store, endpoints::COMMAND_STATUS_PTR_ENDPOINT) {
        Ok(func) => match func.call(&mut *store, ()) {
            Ok(ptr) => {
                if let Err(e) = write_status(memory.data_mut(&mut *store), ptr as u32, &status) {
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
        },
        Err(_) => tracing::trace!(
            "guest has no `{}`, skipping its command status",
            endpoints::COMMAND_STATUS_PTR_ENDPOINT
        ),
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
    let planned = match parsed.malformed_at {
        Some(record) => Err(CommandStatus {
            code: STATUS_MALFORMED_BUFFER,
            record,
            opcode: 0,
        }),
        None => {
            let mut planner = Planner::new(handles, world, module);
            let planned = plan_records(&mut planner, &parsed.records);
            gone.extend_from_slice(planner.gone());
            planned
        }
    };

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
    #[snafu(display(
        "command status {start}..{end} is out of guest memory bounds ({memory_len} bytes)"
    ))]
    StatusOutOfBounds {
        start: usize,
        end: usize,
        memory_len: usize,
    },
}

/// Writes `status` at `ptr` in guest `memory`.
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
pub fn read_commands_from_memory(
    memory: &[u8],
    ptr: i32,
    len: i32,
) -> Result<&[u8], ReadCommandsError> {
    let start = ptr as u32 as usize;
    let end = start.saturating_add(len as u32 as usize);
    memory
        .get(start..end)
        .context(OutOfBoundsSnafu { start, end })
}

/// Splits a raw command buffer into its records, failing at the first that
/// doesn't fit.
pub fn parse_commands(buffer: &[u8]) -> Result<Vec<GuestCommand>, ReadCommandsError> {
    let (records, error) = split_records(buffer);
    match error {
        Some(e) => Err(e),
        None => Ok(records),
    }
}

/// Splits a raw command buffer into the records that fit, noting where it
/// stopped if it didn't reach the end.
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
