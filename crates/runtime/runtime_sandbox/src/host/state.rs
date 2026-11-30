use std::ptr::NonNull;

use bevy::ecs::world::World;
use runtime_consts::sandbox::WASM_MEMORY_LIMIT;
use wasmtime::{StoreLimits, StoreLimitsBuilder};

use crate::{
    direct::QueryRegistry,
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
    /// this script's DIRECT queries and the views bound this stage
    pub(crate) queries: QueryRegistry,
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
            queries: QueryRegistry::default(),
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

    /// this script's DIRECT queries
    pub fn queries(&self) -> &QueryRegistry {
        &self.queries
    }

    /// despawn notices not yet written to the guest
    pub fn notices(&self) -> &NoticeQueue {
        &self.notices
    }
}

unsafe impl Send for HostState {}
unsafe impl Sync for HostState {}

/// Gives the guest call `f` access to `world`. DIRECT views only live inside
/// one such call (one stage, or `main`), so they are cleared on both sides.
pub(crate) fn with_world<R>(
    store: &mut wasmtime::Store<HostState>,
    world: &mut World,
    f: impl FnOnce(&mut wasmtime::Store<HostState>) -> R,
) -> R {
    let state = store.data_mut();
    state.queries.clear_views();
    state.world = Some(NonNull::from(world));
    let result = f(store);
    let state = store.data_mut();
    state.world = None;
    state.queries.clear_views();
    result
}
