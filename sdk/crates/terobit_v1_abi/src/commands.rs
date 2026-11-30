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

pub type Opcode = u32;

/// Size of the record header (opcode + payload length).
pub const HEADER_LEN: usize = 8;

/// Max size of the command buffer that the host will accept, any larger and the
/// script it poisoned 50mb
pub const MAX_COMMAND_BUFFER_SIZE: u32 = 5e7 as u32;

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
/// The HOST rejects the record, and spawns nothing, if the handle wasn't taken
/// from the pool, is already bound, or has the wrong generation.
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
/// The HOST frees the slot and bumps its generation, so the handle goes stale.
/// It rejects the record, and despawns nothing, if the payload isn't exactly 8
/// bytes, or the handle is unknown, not bound, or has the wrong generation. If
/// the entity was already removed from the world, the slot is still freed.
///
/// [`Handle`]: crate::handles::Handle
pub const DESPAWN: Opcode = 1;
