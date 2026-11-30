use std::ptr::NonNull;

use bevy::ecs::world::World;
use runtime_consts::sandbox::WASM_MEMORY_LIMIT;
use wasmtime::{StoreLimits, StoreLimitsBuilder};

use crate::{
    handles::HandleTable,
    owned::{NoticeQueue, ScriptId},
};

pub struct HostState {
    pub(crate) world: Option<NonNull<World>>,
    /// caps how far this script's memory can grow, see [`WASM_MEMORY_LIMIT`]
    pub(crate) limits: StoreLimits,
    /// identifies this script in [`crate::owned::ScriptOwned`] markers
    pub(crate) id: ScriptId,
    /// this script's entity handles, dropped when the script is poisoned
    pub(crate) handles: HandleTable,
    /// handles of this script's entities removed by anything but its own
    /// `DESPAWN`, waiting to be written before a stage
    pub(crate) notices: NoticeQueue,
}

impl HostState {
    pub(crate) fn new() -> Self {
        Self {
            world: None,
            limits: StoreLimitsBuilder::new()
                .memory_size(WASM_MEMORY_LIMIT)
                .build(),
            id: ScriptId::next(),
            handles: HandleTable::default(),
            notices: NoticeQueue::default(),
        }
    }
}

impl HostState {
    /// this script's entity handles
    pub fn handles(&self) -> &HandleTable {
        &self.handles
    }

    /// identifies this script's entities
    pub fn id(&self) -> ScriptId {
        self.id
    }

    /// despawn notices not yet written to the guest
    pub fn notices(&self) -> &NoticeQueue {
        &self.notices
    }
}

unsafe impl Send for HostState {}
unsafe impl Sync for HostState {}

pub(crate) fn with_world<R>(
    store: &mut wasmtime::Store<HostState>,
    world: &mut World,
    f: impl FnOnce(&mut wasmtime::Store<HostState>) -> R,
) -> R {
    store.data_mut().world = Some(NonNull::from(world));
    let result = f(store);
    store.data_mut().world = None;
    result
}
