//! Despawn notices: handles of the GUEST's entities that something other than
//! its own [`DESPAWN`](crate::commands::DESPAWN) removed.
//!
//! When host code, a parent's despawn or a scene unload removes an entity a
//! module spawned, the HOST frees the slot, bumps its generation and queues
//! the handle for that module. Before every update stage it writes up to
//! [`DESPAWN_NOTICE_CAPACITY`] of them into the [`DespawnNotices`] the GUEST
//! exports (see
//! [`DESPAWN_NOTICES_PTR_ENDPOINT`](crate::endpoints::DESPAWN_NOTICES_PTR_ENDPOINT)),
//! overwriting the previous stage's. If more are queued, `overflow` is 1 and
//! the rest come in the next stages.
//!
//! The handles are already stale when the GUEST reads them: they only say
//! which entity is gone. A module's own `DESPAWN` never produces a notice.
//!
//! The HOST never reads this buffer back.

use crate::handles::Handle;

/// Max handles one [`DespawnNotices`] holds.
pub const DESPAWN_NOTICE_CAPACITY: usize = 64;

/// Handles despawned since the previous stage, written by the HOST.
///
/// | bytes                                 | field                                      |
/// |---------------------------------------|--------------------------------------------|
/// | `u32` (LE)                            | `count`, at most [`DESPAWN_NOTICE_CAPACITY`] |
/// | `u32` (LE)                            | `overflow`, 1 if more are queued, else 0   |
/// | `[Handle; DESPAWN_NOTICE_CAPACITY]`   | `handles`, only `..count` are valid        |
///
/// [`DESPAWN_NOTICES_LEN`] bytes (520), no padding.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct DespawnNotices {
    pub count: u32,
    pub overflow: u32,
    pub handles: [Handle; DESPAWN_NOTICE_CAPACITY],
}

impl DespawnNotices {
    /// No notices, the GUEST's state before the HOST first writes it.
    pub const EMPTY: Self = Self {
        count: 0,
        overflow: 0,
        handles: [Handle {
            slot: 0,
            generation: 0,
        }; DESPAWN_NOTICE_CAPACITY],
    };
}

/// Byte length of [`DespawnNotices`].
pub const DESPAWN_NOTICES_LEN: usize = core::mem::size_of::<DespawnNotices>();

const _: () =
    assert!(DESPAWN_NOTICES_LEN == 8 + crate::handles::HANDLE_LEN * DESPAWN_NOTICE_CAPACITY);
const _: () = assert!(core::mem::offset_of!(DespawnNotices, handles) == 8);
