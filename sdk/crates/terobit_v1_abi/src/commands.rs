//! Layout of the command buffer the GUEST writes and the HOST reads.
//!
//! The buffer is a flat list of records, each laid out as:
//!
//! | bytes          | field                                  |
//! |----------------|----------------------------------------|
//! | `u32` (LE)     | opcode, one of the constants below     |
//! | `u32` (LE)     | payload length in bytes                |
//! | `[u8; length]` | payload, format depends on the opcode  |
//!
//! The HOST reads the buffer at the end of every cycle (through the
//! [`COMMANDS_PTR_ENDPOINT`](crate::endpoints::COMMANDS_PTR_ENDPOINT) and
//! [`COMMANDS_LEN_ENDPOINT`](crate::endpoints::COMMANDS_LEN_ENDPOINT) exports),
//! or immediately when the GUEST calls
//! [`flush_commands`](crate::crosspoints::commands::flush_commands).
//!
//! # All or nothing
//!
//! Each buffer is applied whole or not at all. The HOST first decodes and
//! checks every record, tracking each handle through the buffer (so a
//! [`SPAWN`] then a [`DESPAWN`] of the same handle is fine), without touching
//! the scene. If any record fails, nothing in the buffer is applied, every
//! handle named by a [`SPAWN`] in it is freed (so it goes stale), and the
//! reason is reported in a [`CommandStatus`]. Records are applied in order.
//!
//! The HOST writes a [`CommandStatus`] after every buffer it reads: at the end
//! of a stage through
//! [`COMMAND_STATUS_PTR_ENDPOINT`](crate::endpoints::COMMAND_STATUS_PTR_ENDPOINT),
//! and on a flush to the same place, also returning the code.

/// identifies a command record's kind
pub type Opcode = u32;

/// Size of the record header (opcode + payload length).
pub const HEADER_LEN: usize = 8;

/// Max size of the command buffer that the host will accept, any larger and the
/// module it poisoned 50mb
pub const MAX_COMMAND_BUFFER_SIZE: u32 = 50_000_000;

/// Spawn a new entity bound to a handle the GUEST took from its pool.
///
/// | bytes                    | field                                    |
/// |--------------------------|------------------------------------------|
/// | [`Handle`] (8 bytes)     | handle to bind, see [`crate::handles`]   |
/// | rest                     | component records, see below             |
///
/// Each component record is `u32` (LE) id, `u32` (LE) length, then `length`
/// bytes.
///
/// The record fails, rejecting its whole buffer, if the payload is shorter
/// than a handle, the handle wasn't taken from the pool, is already bound or
/// has the wrong generation, or any component is malformed, the wrong size,
/// out of range or unknown. The spawned entity is marked as the GUEST's, so
/// if anything else removes it the GUEST gets a despawn notice.
///
/// Format change: the handle prefix is new. Earlier payloads were only the
/// component records.
///
/// [`Handle`]: crate::handles::Handle
pub const SPAWN: Opcode = 0;

/// Despawn an entity the GUEST spawned, by its handle.
///
/// | bytes                    | field                                        |
/// |--------------------------|----------------------------------------------|
/// | [`Handle`] (8 bytes)     | handle of the entity, see [`crate::handles`] |
///
/// The payload is exactly one handle, nothing else.
///
/// The HOST frees the slot and bumps its generation, so the handle goes stale,
/// and later records in the same buffer see it as stale. The record fails,
/// rejecting its whole buffer, if the payload isn't exactly 8 bytes, or the
/// handle is unknown, not bound (or spawned earlier in the buffer), or has the
/// wrong generation. If the entity was already removed from the world, the
/// slot is still freed. A GUEST's own despawn never produces a despawn notice.
///
/// [`Handle`]: crate::handles::Handle
pub const DESPAWN: Opcode = 1;

/// Insert components onto an entity the GUEST spawned. A component the
/// entity already has is replaced.
///
/// | bytes                    | field                                        |
/// |--------------------------|----------------------------------------------|
/// | [`Handle`] (8 bytes)     | handle of the entity, see [`crate::handles`] |
/// | rest                     | component records, same format as [`SPAWN`]  |
///
/// The record fails, rejecting its whole buffer, if the payload is shorter
/// than a handle, the handle is unknown, not bound (or spawned earlier in the
/// buffer) or has the wrong generation, its entity no longer exists
/// ([`STATUS_ENTITY_GONE`]), or any component fails like in [`SPAWN`].
///
/// [`Handle`]: crate::handles::Handle
pub const INSERT: Opcode = 2;

/// Remove components from an entity the GUEST spawned. Components the entity
/// doesn't have are ignored.
///
/// | bytes                    | field                                        |
/// |--------------------------|----------------------------------------------|
/// | [`Handle`] (8 bytes)     | handle of the entity, see [`crate::handles`] |
/// | rest                     | `u32` (LE) component ids, 4 bytes each       |
///
/// The record fails, rejecting its whole buffer, if the payload is shorter
/// than a handle, the ids aren't a whole number of `u32`s, any id is unknown,
/// or the handle fails like in [`INSERT`].
///
/// [`Handle`]: crate::handles::Handle
pub const REMOVE: Opcode = 3;

/// Result of applying one command buffer, written by the HOST.
///
/// | bytes      | field                                                   |
/// |------------|---------------------------------------------------------|
/// | `u32` (LE) | `code`, [`STATUS_OK`] or one of the `STATUS_*` reasons  |
/// | `u32` (LE) | `record`, index of the failing record, or [`NO_RECORD`] |
/// | `u32` (LE) | `opcode`, opcode of the failing record, else 0          |
///
/// [`COMMAND_STATUS_LEN`] bytes (12), no padding. On [`STATUS_OK`], `record`
/// is [`NO_RECORD`] and `opcode` is 0.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct CommandStatus {
    /// [`STATUS_OK`] or one of the `STATUS_*` reasons
    pub code: u32,
    /// index of the failing record, or [`NO_RECORD`]
    pub record: u32,
    /// opcode of the failing record, else 0
    pub opcode: u32,
}

impl CommandStatus {
    /// The buffer was applied.
    pub const OK: Self = Self {
        code: STATUS_OK,
        record: NO_RECORD,
        opcode: 0,
    };
}

/// Byte length of [`CommandStatus`].
pub const COMMAND_STATUS_LEN: usize = core::mem::size_of::<CommandStatus>();

const _: () = assert!(COMMAND_STATUS_LEN == 12);

/// [`CommandStatus::record`] when no single record is to blame.
pub const NO_RECORD: u32 = u32::MAX;

/// Every record was applied.
pub const STATUS_OK: u32 = 0;
/// A record header or payload length runs past the end of the buffer, or the
/// buffer is outside guest memory.
///
/// `record` is the first record that doesn't fit, or [`NO_RECORD`] if the
/// buffer couldn't be read at all.
pub const STATUS_MALFORMED_BUFFER: u32 = 1;
/// The opcode isn't one this HOST knows.
pub const STATUS_UNKNOWN_OPCODE: u32 = 2;
/// The payload is the wrong length for its opcode: too short for a handle, a
/// [`DESPAWN`] that isn't exactly one handle, or a [`REMOVE`] id list that
/// isn't a whole number of `u32`s.
pub const STATUS_BAD_PAYLOAD: u32 = 3;
/// The handle's slot was never handed out.
pub const STATUS_UNKNOWN_HANDLE: u32 = 4;
/// The handle's generation doesn't match its slot: the entity it named is
/// gone.
pub const STATUS_STALE_HANDLE: u32 = 5;
/// The handle is in the wrong state for the record: a [`SPAWN`] of a handle
/// that wasn't taken from the pool or is already bound, or another command on
/// a handle that isn't bound.
pub const STATUS_WRONG_HANDLE_STATE: u32 = 6;
/// The handle was bound, but its entity no longer exists. The HOST frees the
/// slot and queues a despawn notice for it (see [`crate::notices`]).
pub const STATUS_ENTITY_GONE: u32 = 7;
/// A component record is malformed, the wrong size, or has out of range
/// values.
pub const STATUS_BAD_COMPONENT: u32 = 8;
/// A component id isn't one this HOST knows.
pub const STATUS_UNKNOWN_COMPONENT: u32 = 9;
/// Applying the buffer would give the module more rigid bodies than
/// `MAX_MODULE_BODIES` (1,024) or more colliders than `MAX_MODULE_COLLIDERS`
/// (2,048), or all modules together more than four times that.
///
/// Counted record by record, as the buffer would apply.
pub const STATUS_LIMIT_REACHED: u32 = 10;
/// A `SPAWN`, `DESPAWN`, `INSERT` or `REMOVE` names a read-only handle: one a
/// physics query gave the module for an entity it doesn't own.
pub const STATUS_READ_ONLY_HANDLE: u32 = 11;
