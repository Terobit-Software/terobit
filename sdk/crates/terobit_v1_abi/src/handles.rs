//! Per-module entity handles and the handle pool the HOST fills for the GUEST.
//!
//! A [`Handle`] names one of the module's own entities, or, read-only, an
//! entity a physics query hit that the module doesn't own (see
//! [`crate::ecs::physics`]). Slots index that module's table only, so a
//! handle means nothing to any other module.
//!
//! The HOST hands out handles through a [`HandlePool`] the GUEST exports (see
//! [`HANDLE_POOL_PTR_ENDPOINT`](crate::endpoints::HANDLE_POOL_PTR_ENDPOINT)).
//! Before `main`, before every update stage and after every command apply, the
//! HOST tops the pool up to [`HANDLE_POOL_CAPACITY`]. The GUEST takes a handle
//! by decrementing `count` and reading `handles[count]`, then names it in a
//! [`SPAWN`](crate::commands::SPAWN) record.
//!
//! The HOST only trusts `count`; it rewrites every entry each refill.

/// A module's reference to one of its own entities.
///
/// | bytes      | field      |
/// |------------|------------|
/// | `u32` (LE) | slot       |
/// | `u32` (LE) | generation |
///
/// The generation goes up each time the slot is freed, so a stale handle never
/// names a newer entity.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Handle {
    /// which slot in the module's handle table
    pub slot: u32,
    /// bumped each time the slot is freed
    pub generation: u32,
}

/// Byte length of [`Handle`].
pub const HANDLE_LEN: usize = core::mem::size_of::<Handle>();

const _: () = assert!(HANDLE_LEN == 8);

impl Handle {
    /// Encodes the handle as it appears in command payloads.
    #[must_use]
    pub const fn to_le_bytes(self) -> [u8; HANDLE_LEN] {
        let s = self.slot.to_le_bytes();
        let g = self.generation.to_le_bytes();
        [s[0], s[1], s[2], s[3], g[0], g[1], g[2], g[3]]
    }

    /// Decodes a handle written by [`to_le_bytes`](Self::to_le_bytes).
    #[must_use]
    pub const fn from_le_bytes(b: [u8; HANDLE_LEN]) -> Self {
        Self {
            slot: u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            generation: u32::from_le_bytes([b[4], b[5], b[6], b[7]]),
        }
    }
}

/// A handle that names nothing: a query hit the HOST couldn't give a handle
/// to. No slot ever reaches `u32::MAX`, so it never matches a real handle.
pub const NULL_HANDLE: Handle = Handle {
    slot: u32::MAX,
    generation: u32::MAX,
};

impl Handle {
    /// Whether this is [`NULL_HANDLE`].
    #[must_use]
    pub const fn is_null(self) -> bool {
        self.slot == NULL_HANDLE.slot && self.generation == NULL_HANDLE.generation
    }
}

/// A pointer or length is outside guest memory, or negative.
pub const HANDLE_OUT_OF_BOUNDS: i32 = -1;
/// The output length isn't the component's size.
pub const HANDLE_BAD_LENGTH: i32 = -2;
/// The component id isn't one this HOST knows.
pub const HANDLE_UNKNOWN_COMPONENT: i32 = -3;
/// The handle was never handed out, is on an old generation, isn't bound
/// to an entity yet, or its entity is gone.
pub const HANDLE_STALE: i32 = -4;
/// The handle is one of the module's own, not a read-only one.
pub const HANDLE_NOT_FOREIGN: i32 = -5;
/// The call came from outside a stage.
pub const HANDLE_UNAVAILABLE: i32 = -6;

/// Max handles the pool holds at once.
pub const HANDLE_POOL_CAPACITY: usize = 256;

/// Handles reserved for the GUEST, written by the HOST.
///
/// | bytes                                    | field                          |
/// |------------------------------------------|--------------------------------|
/// | `u32` (LE)                               | `count`, at most [`HANDLE_POOL_CAPACITY`] |
/// | `[Handle; HANDLE_POOL_CAPACITY]`         | `handles`, only `..count` are valid |
///
/// [`HANDLE_POOL_LEN`] bytes (2052), no padding.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct HandlePool {
    /// how many handles are valid, at most [`HANDLE_POOL_CAPACITY`]
    pub count: u32,
    /// the handles; only `..count` are valid
    pub handles: [Handle; HANDLE_POOL_CAPACITY],
}

impl HandlePool {
    /// A pool with no handles, the GUEST's state before the HOST first fills
    /// it.
    pub const EMPTY: Self = Self {
        count: 0,
        handles: [Handle {
            slot: 0,
            generation: 0,
        }; HANDLE_POOL_CAPACITY],
    };
}

/// Byte offset of [`HandlePool::count`].
pub const HANDLE_POOL_COUNT_OFFSET: usize = 0;
/// Byte offset of [`HandlePool::handles`].
pub const HANDLE_POOL_HANDLES_OFFSET: usize = 4;
/// Byte length of [`HandlePool`].
pub const HANDLE_POOL_LEN: usize = core::mem::size_of::<HandlePool>();

const _: () =
    assert!(HANDLE_POOL_LEN == HANDLE_POOL_HANDLES_OFFSET + HANDLE_LEN * HANDLE_POOL_CAPACITY);
const _: () = assert!(core::mem::offset_of!(HandlePool, handles) == HANDLE_POOL_HANDLES_OFFSET);
