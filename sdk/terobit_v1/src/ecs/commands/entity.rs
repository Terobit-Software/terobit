use terobit_v1_abi::{
    commands::{Opcode, DESPAWN, INSERT, REMOVE, SPAWN},
    handles::Handle,
};

use crate::ecs::{components::ComponentId, Command};

/// Spawns a new entity.
pub struct Spawn {
    handle: Handle,
    // id, raw bytes
    components: Vec<(ComponentId, Vec<u8>)>,
}

impl Spawn {
    /// A spawn bound to `handle`, which must come from the handle pool.
    pub(crate) const fn new(handle: Handle, components: Vec<(ComponentId, Vec<u8>)>) -> Self {
        Self { handle, components }
    }
}

impl Command for Spawn {
    const OPCODE: Opcode = SPAWN;

    /// Payload: the handle (`slot: u32 LE`, `generation: u32 LE`), then for
    /// each component `id: u32 LE`, `len: u32 LE`, then `len` bytes.
    fn encode(&self, payload: &mut Vec<u8>) {
        payload.extend_from_slice(&self.handle.to_le_bytes());
        encode_components(&self.components, payload);
    }
}

/// Writes each component as `id: u32 LE`, `len: u32 LE`, then `len` bytes.
fn encode_components(components: &[(ComponentId, Vec<u8>)], payload: &mut Vec<u8>) {
    for (id, bytes) in components {
        payload.extend_from_slice(&id.to_le_bytes()); // the component id
        payload.extend_from_slice(&crate::abi::u32_of(bytes.len()).to_le_bytes()); // the payload length
        payload.extend_from_slice(bytes); // the payload
    }
}

/// Despawns an entity this module spawned.
pub struct Despawn {
    handle: Handle,
}

impl Despawn {
    /// A despawn of the entity bound to `handle`.
    pub(crate) const fn new(handle: Handle) -> Self {
        Self { handle }
    }
}

impl Command for Despawn {
    const OPCODE: Opcode = DESPAWN;

    /// Payload: the handle (`slot: u32 LE`, `generation: u32 LE`), nothing
    /// else.
    fn encode(&self, payload: &mut Vec<u8>) {
        payload.extend_from_slice(&self.handle.to_le_bytes());
    }
}

/// Inserts components onto an entity this module spawned, replacing any it
/// already has.
pub struct Insert {
    handle: Handle,
    // id, raw bytes
    components: Vec<(ComponentId, Vec<u8>)>,
}

impl Insert {
    /// An insert onto the entity bound to `handle`.
    pub(crate) const fn new(handle: Handle, components: Vec<(ComponentId, Vec<u8>)>) -> Self {
        Self { handle, components }
    }
}

impl Command for Insert {
    const OPCODE: Opcode = INSERT;

    /// Payload: the handle (`slot: u32 LE`, `generation: u32 LE`), then the
    /// components in the same format as [`Spawn`].
    fn encode(&self, payload: &mut Vec<u8>) {
        payload.extend_from_slice(&self.handle.to_le_bytes());
        encode_components(&self.components, payload);
    }
}

/// Removes components from an entity this module spawned.
pub struct Remove {
    handle: Handle,
    ids: &'static [ComponentId],
}

impl Remove {
    /// A remove of `ids` from the entity bound to `handle`.
    pub(crate) const fn new(handle: Handle, ids: &'static [ComponentId]) -> Self {
        Self { handle, ids }
    }
}

impl Command for Remove {
    const OPCODE: Opcode = REMOVE;

    /// Payload: the handle (`slot: u32 LE`, `generation: u32 LE`), then each
    /// component id as a `u32 LE`.
    fn encode(&self, payload: &mut Vec<u8>) {
        payload.extend_from_slice(&self.handle.to_le_bytes());
        for id in self.ids {
            payload.extend_from_slice(&id.to_le_bytes());
        }
    }
}
