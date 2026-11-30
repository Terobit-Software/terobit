#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Handle {
    pub slot: u32,
    pub generation: u32,
}

pub const HANDLE_LEN: usize = core::mem::size_of::<Handle>();

const _: () = assert!(HANDLE_LEN == 8);

impl Handle {
    pub const fn to_le_bytes(self) -> [u8; HANDLE_LEN] {
        let s = self.slot.to_le_bytes();
        let g = self.generation.to_le_bytes();
        [s[0], s[1], s[2], s[3], g[0], g[1], g[2], g[3]]
    }

    pub const fn from_le_bytes(b: [u8; HANDLE_LEN]) -> Self {
        Self {
            slot: u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            generation: u32::from_le_bytes([b[4], b[5], b[6], b[7]]),
        }
    }
}

pub const HANDLE_POOL_CAPACITY: usize = 256;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct HandlePool {
    pub count: u32,
    pub handles: [Handle; HANDLE_POOL_CAPACITY],
}

impl HandlePool {
    pub const EMPTY: Self = Self {
        count: 0,
        handles: [Handle {
            slot: 0,
            generation: 0,
        }; HANDLE_POOL_CAPACITY],
    };
}

pub const HANDLE_POOL_COUNT_OFFSET: usize = 0;
pub const HANDLE_POOL_HANDLES_OFFSET: usize = 4;
pub const HANDLE_POOL_LEN: usize = core::mem::size_of::<HandlePool>();

const _: () =
    assert!(HANDLE_POOL_LEN == HANDLE_POOL_HANDLES_OFFSET + HANDLE_LEN * HANDLE_POOL_CAPACITY);
const _: () = assert!(core::mem::offset_of!(HandlePool, handles) == HANDLE_POOL_HANDLES_OFFSET);
