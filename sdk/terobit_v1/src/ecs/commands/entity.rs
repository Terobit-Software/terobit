use terobit_v1_abi::{
    commands::{Opcode, SPAWN},
    handles::Handle,
};

use crate::ecs::{Command, components::ComponentId};

pub struct Spawn {
    handle: Handle,
    // id, raw bytes
    components: Vec<(ComponentId, Vec<u8>)>,
}

impl Spawn {
    pub(crate) fn new(handle: Handle, components: Vec<(ComponentId, Vec<u8>)>) -> Self {
        Self { handle, components }
    }
}

impl Command for Spawn {
    const OPCODE: Opcode = SPAWN;

    fn encode(&self, payload: &mut Vec<u8>) {
        payload.extend_from_slice(&self.handle.to_le_bytes());
        for (id, bytes) in &self.components {
            payload.extend_from_slice(&id.to_le_bytes()); // the component id
            payload.extend_from_slice(&(bytes.len() as u32).to_le_bytes()); // the payload length
            payload.extend_from_slice(bytes); // the payload
        }
    }
}
