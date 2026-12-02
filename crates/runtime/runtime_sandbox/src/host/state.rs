use std::ptr::NonNull;

use bevy::ecs::world::World;
use runtime_consts::sandbox::WASM_MEMORY_LIMIT;
use wasmtime::{StoreLimits, StoreLimitsBuilder};

use crate::{
    contacts::ContactQueue,
    direct::QueryRegistry,
    handles::HandleTable,
    mirror::MirrorRegistry,
    owned::{ModuleId, NoticeQueue},
};

/// what host functions can reach while a module runs: its world, handles,
/// mirrors and queues
pub struct HostState {
    pub(crate) world: Option<NonNull<World>>,
    /// caps how far this module's memory can grow, see [`WASM_MEMORY_LIMIT`]
    pub(crate) limits: StoreLimits,
    /// identifies this module in [`crate::owned::ModuleOwned`] markers
    pub(crate) id: ModuleId,
    /// this module's entity handles, dropped when the module is poisoned
    pub(crate) handles: HandleTable,
    /// handles of this module's entities removed by anything but its own
    /// `DESPAWN`, waiting to be written before a stage
    pub(crate) notices: NoticeQueue,
    /// contact events about this module's entities, waiting to be written
    /// before a stage
    pub(crate) contacts: ContactQueue,
    /// this module's DIRECT queries and the views bound this stage
    pub(crate) queries: QueryRegistry,
    /// this module's MIRROR queries
    pub(crate) mirrors: MirrorRegistry,
    /// set while the host is inside the guest's mirror reserve export, where
    /// query and mirror calls are refused
    pub(crate) in_reserve: bool,
    /// physics queries made in this stage call, reset by `with_world`
    pub(crate) physics_queries: u32,
    /// colliders this stage call's physics queries may still reach, reset
    /// by `with_world`
    pub(crate) physics_query_budget: runtime_physics::QueryBudget,
}

impl HostState {
    pub(crate) fn new() -> Self {
        Self {
            world: None,
            limits: StoreLimitsBuilder::new()
                .memory_size(WASM_MEMORY_LIMIT)
                .build(),
            id: ModuleId::next(),
            handles: HandleTable::default(),
            notices: NoticeQueue::default(),
            contacts: ContactQueue::default(),
            queries: QueryRegistry::default(),
            mirrors: MirrorRegistry::default(),
            in_reserve: false,
            physics_queries: 0,
            physics_query_budget: stage_query_budget(),
        }
    }
}

impl HostState {
    /// this module's entity handles
    #[must_use]
    pub const fn handles(&self) -> &HandleTable {
        &self.handles
    }

    /// identifies this module's entities
    #[must_use]
    pub const fn id(&self) -> ModuleId {
        self.id
    }

    /// this module's DIRECT queries
    #[must_use]
    pub const fn queries(&self) -> &QueryRegistry {
        &self.queries
    }

    /// this module's MIRROR queries
    #[must_use]
    pub const fn mirrors(&self) -> &MirrorRegistry {
        &self.mirrors
    }

    /// every part a mirror sync needs, split, for benches
    #[doc(hidden)]
    pub const fn parts_mut(
        &mut self,
    ) -> (
        ModuleId,
        &mut HandleTable,
        &mut QueryRegistry,
        &mut MirrorRegistry,
    ) {
        (
            self.id,
            &mut self.handles,
            &mut self.queries,
            &mut self.mirrors,
        )
    }

    /// state for benches: a module whose handle and mirror caps are raised
    /// past what the runtime allows, so large mirrors can be measured
    #[doc(hidden)]
    #[must_use]
    pub fn with_limits(max_handles: u32, max_mirror_rows: u32, max_mirror_bytes: u64) -> Self {
        let mut state = Self::new();
        state.handles = HandleTable::with_max_live(max_handles);
        state.mirrors = MirrorRegistry::with_limits(max_mirror_rows, max_mirror_bytes);
        state
    }

    /// despawn notices not yet written to the guest
    #[must_use]
    pub const fn notices(&self) -> &NoticeQueue {
        &self.notices
    }

    /// contact notices not yet written to the guest
    #[must_use]
    pub const fn contacts(&self) -> &ContactQueue {
        &self.contacts
    }
}

unsafe impl Send for HostState {}
unsafe impl Sync for HostState {}

/// Gives the guest call `f` access to `world`. DIRECT views only live inside
/// one such call (one stage, or `main`), so they are cleared on both sides.
pub fn with_world<R>(
    store: &mut wasmtime::Store<HostState>,
    world: &mut World,
    f: impl FnOnce(&mut wasmtime::Store<HostState>) -> R,
) -> R {
    let state = store.data_mut();
    state.queries.clear_views();
    state.physics_queries = 0;
    state.physics_query_budget = stage_query_budget();
    state.world = Some(NonNull::from(world));
    let result = f(store);
    let state = store.data_mut();
    state.world = None;
    state.queries.clear_views();
    result
}

/// what one stage call's physics queries may reach
const fn stage_query_budget() -> runtime_physics::QueryBudget {
    runtime_physics::QueryBudget::new(
        runtime_consts::physics::MAX_PHYSICS_QUERY_COLLIDERS_PER_STAGE,
    )
}
