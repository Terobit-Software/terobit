//! Per-module entity handles and the handle pool the HOST fills for the GUEST.
//!
//! A [`Handle`] names one of the module's own entities. Slots index that
//! module's table only, so a handle means nothing to any other module.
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
    pub slot: u32,
    pub generation: u32,
}

/// Byte length of [`Handle`].
pub const HANDLE_LEN: usize = core::mem::size_of::<Handle>();

const _: () = assert!(HANDLE_LEN == 8);

impl Handle {
    /// Encodes the handle as it appears in command payloads.
    pub const fn to_le_bytes(self) -> [u8; HANDLE_LEN] {
        let s = self.slot.to_le_bytes();
        let g = self.generation.to_le_bytes();
        [s[0], s[1], s[2], s[3], g[0], g[1], g[2], g[3]]
    }

    /// Decodes a handle written by [`to_le_bytes`](Self::to_le_bytes).
    pub const fn from_le_bytes(b: [u8; HANDLE_LEN]) -> Self {
        Self {
            slot: u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            generation: u32::from_le_bytes([b[4], b[5], b[6], b[7]]),
        }
    }
}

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
    pub count: u32,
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
