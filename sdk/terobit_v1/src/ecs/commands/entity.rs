use terobit_v1_abi::{
    commands::{DESPAWN, Opcode, SPAWN},
    handles::Handle,
};

use crate::ecs::{Command, components::ComponentId};

/// Spawns a new entity.
pub struct Spawn {
    handle: Handle,
    // id, raw bytes
    components: Vec<(ComponentId, Vec<u8>)>,
}

impl Spawn {
    /// A spawn bound to `handle`, which must come from the handle pool.
    pub(crate) fn new(handle: Handle, components: Vec<(ComponentId, Vec<u8>)>) -> Self {
        Self { handle, components }
    }
}

impl Command for Spawn {
    const OPCODE: Opcode = SPAWN;

    /// Payload: the handle (`slot: u32 LE`, `generation: u32 LE`), then for
    /// each component `id: u32 LE`, `len: u32 LE`, then `len` bytes.
    fn encode(&self, payload: &mut Vec<u8>) {
        payload.extend_from_slice(&self.handle.to_le_bytes());
        for (id, bytes) in &self.components {
            payload.extend_from_slice(&id.to_le_bytes()); // the component id
            payload.extend_from_slice(&(bytes.len() as u32).to_le_bytes()); // the payload length
            payload.extend_from_slice(bytes); // the payload
        }
    }
}

/// Despawns an entity this script spawned.
pub struct Despawn {
    handle: Handle,
}

impl Despawn {
    /// A despawn of the entity bound to `handle`.
    pub(crate) fn new(handle: Handle) -> Self {
        Self { handle }
    }
}

impl Command for Despawn {
    const OPCODE: Opcode = DESPAWN;

    /// Payload: the handle (`slot: u32 LE`, `generation: u32 LE`), nothing else.
    fn encode(&self, payload: &mut Vec<u8>) {
        payload.extend_from_slice(&self.handle.to_le_bytes());
    }
}
