//! Contact notices (see `terobit_v1_abi::notices`): physics' contact events
//! routed to the modules whose entities they are about.
//!
//! Once per physics tick, right before the post-physics stage (so after
//! `SyncOut`), [`route_contacts`] reads [`PhysicsWorld::contact_events`] and
//! queues each event for every module that owns one of its two entities
//! with a collider that reports events:
//!
//! - the module's entity is `this`; when both are the module's, the event is
//!   queued once, with the reporting one (or the one spawned first) as `this`
//! - `other` is the module's own handle, a read-only handle to another module's
//!   entity (from [`handle_for`], so the same as a query's, under the same
//!   cap), or null for an entity no module owns
//!
//! Each module's [`ContactQueue`] holds at most
//! [`MAX_MODULE_CONTACT_NOTICES`]; past that new events are counted as
//! dropped. Before every stage [`write_contact_notices`] writes the next
//! batch into the guest's buffer.
//!
//! An entity despawned in the tick (or removed collider) still has its stop
//! routed. Its `ModuleOwned` marker is gone by then, so an observer keeps
//! who owned each removed collider in [`ContactRouting`] until the step that
//! reports it.

use std::collections::VecDeque;

use bevy::ecs::{
    entity::{Entity, EntityHashMap},
    lifecycle::Remove,
    observer::On,
    resource::Resource,
    system::{Query, Res, ResMut},
    world::{Mut, World},
};
use runtime_consts::sandbox::MAX_MODULE_CONTACT_NOTICES;
use runtime_physics::{ContactEvent, ContactKind, PhysicsCollider, PhysicsWorld};
use snafu::{Snafu, ensure};
use terobit_v1_abi::{
    ecs::physics::HIT_HANDLE_REFUSED,
    endpoints,
    handles::{Handle, NULL_HANDLE},
    notices::{
        CONTACT_HAS_POINT, CONTACT_NOTICE_CAPACITY, CONTACT_NOTICES_LEN, CONTACT_OTHER_FOREIGN,
        CONTACT_OTHER_REFUSED, CONTACT_REMOVED, CONTACT_SENSOR, CONTACT_STARTED, CONTACT_STOPPED,
        ContactEvent as AbiEvent, ContactNotices,
    },
};

use crate::{
    HostState, RuntimeSandboxResource,
    handles::HandleTable,
    owned::{ModuleId, ModuleOwned},
    physics_query::handle_for,
};

/// Contact events queued for one module, oldest first.
#[derive(Debug, Default)]
pub struct ContactQueue {
    events: VecDeque<AbiEvent>,
    /// events that didn't fit since the last write
    dropped: u32,
}

impl ContactQueue {
    /// Queues `event`, or counts it as dropped if the queue is full.
    pub fn push(&mut self, event: AbiEvent) {
        if self.events.len() >= MAX_MODULE_CONTACT_NOTICES as usize {
            if self.dropped == 0 {
                tracing::debug!(
                    "Module has {MAX_MODULE_CONTACT_NOTICES} contact notices it hasn't read, dropping new ones"
                );
            }
            self.dropped = self.dropped.saturating_add(1);
            return;
        }
        self.events.push_back(event);
    }

    /// Queued events, oldest first.
    pub fn iter(&self) -> impl Iterator<Item = &AbiEvent> {
        self.events.iter()
    }

    /// how many events are queued
    #[must_use]
    pub fn len(&self) -> usize {
        self.events.len()
    }

    /// whether no events are queued
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// Events dropped since the last batch was taken.
    #[must_use]
    pub const fn dropped(&self) -> u32 {
        self.dropped
    }

    /// Takes up to [`CONTACT_NOTICE_CAPACITY`] events and the drop count
    /// into a buffer, setting `overflow` if more stay queued.
    pub fn take_batch(&mut self) -> ContactNotices {
        let mut notices = ContactNotices::EMPTY;
        let n = self.events.len().min(CONTACT_NOTICE_CAPACITY);
        for (slot, event) in notices.events.iter_mut().zip(self.events.drain(..n)) {
            *slot = event;
        }
        notices.count = crate::abi::u32_of(n);
        notices.overflow = u32::from(!self.events.is_empty());
        notices.dropped = std::mem::take(&mut self.dropped);
        notices
    }

    /// Puts a batch back at the front, oldest first, and its drop count back,
    /// e.g. after it couldn't be written to the guest.
    pub fn restore(&mut self, notices: &ContactNotices) {
        let n = (notices.count as usize).min(CONTACT_NOTICE_CAPACITY);
        for event in notices.events.iter().take(n).rev() {
            self.events.push_front(*event);
        }
        self.dropped = self.dropped.saturating_add(notices.dropped);
    }
}

/// What routing remembers between ticks.
#[derive(Resource, Debug, Default)]
pub struct ContactRouting {
    /// the physics step whose events were routed last, so a tick's events
    /// are never routed twice
    last_step: Option<u64>,
    /// the owner of each module collider removed since its step, and the
    /// step count when it was removed: its stop comes in the next step
    removed: EntityHashMap<(ModuleOwned, u64)>,
}

/// Remembers who owned a collider being removed (or despawned), while its
/// `ModuleOwned` marker is still there, for the stop the next step reports.
#[allow(
    clippy::needless_pass_by_value,
    reason = "bevy system params are taken by value"
)]
pub fn on_owned_collider_removed(
    event: On<Remove<PhysicsCollider>>,
    owned: Query<&ModuleOwned>,
    physics: Option<Res<PhysicsWorld>>,
    routing: Option<ResMut<ContactRouting>>,
) {
    let (Some(physics), Some(mut routing)) = (physics, routing) else {
        return;
    };
    if let Ok(owner) = owned.get(event.entity) {
        routing
            .removed
            .insert(event.entity, (*owner, physics.steps()));
    }
}

/// The module that owns `entity`, live or removed since the step.
fn owner(
    world: &World,
    removed: &EntityHashMap<(ModuleOwned, u64)>,
    entity: Entity,
) -> Option<ModuleOwned> {
    world
        .get::<ModuleOwned>(entity)
        .copied()
        .or_else(|| removed.get(&entity).map(|(owner, _)| *owner))
}

/// The handle and `CONTACT_OTHER_*` flags `module` gets for `other`.
fn other_handle(
    world: &mut World,
    module: ModuleId,
    table: &mut HandleTable,
    other: Entity,
    owner: Option<ModuleOwned>,
) -> (Handle, u32) {
    match owner {
        // its own: the handle it spawned it with, stale if it is gone
        Some(owner) if owner.module == module => (owner.handle, 0),
        Some(_) if world.get_entity(other).is_ok() => {
            let (handle, hit) = handle_for(world, module, table, other);
            let mut flags = CONTACT_OTHER_FOREIGN;
            if hit & HIT_HANDLE_REFUSED != 0 {
                flags |= CONTACT_OTHER_REFUSED;
            }
            (handle, flags)
        }
        // another module's, already despawned: the handle the module held,
        // which its despawn notice is about to free, or none
        Some(_) => (
            table.held_foreign(other).unwrap_or(NULL_HANDLE),
            CONTACT_OTHER_FOREIGN,
        ),
        None => (NULL_HANDLE, 0),
    }
}

/// `event` as `this` sees it, `other` resolved.
fn abi_event(
    event: &ContactEvent,
    this_is_a: bool,
    this: Handle,
    other: (Handle, u32),
) -> AbiEvent {
    let mut flags = other.1;
    if event.sensor {
        flags |= CONTACT_SENSOR;
    }
    if event.removed {
        flags |= CONTACT_REMOVED;
    }
    let (point, normal) = event.contact.map_or(([0.0; 3], [0.0; 3]), |contact| {
        flags |= CONTACT_HAS_POINT;
        // physics' normal points from a to b; ours from other to this
        let normal = if this_is_a {
            contact.normal.map(|n| -n)
        } else {
            contact.normal
        };
        (contact.point, normal)
    });
    AbiEvent {
        kind: match event.kind {
            ContactKind::Started => CONTACT_STARTED,
            ContactKind::Stopped => CONTACT_STOPPED,
        },
        flags,
        this,
        other: other.0,
        point,
        normal,
    }
}

/// The modules an event goes to: `(module, this is a)`, at most one per
/// module.
fn recipients(
    event: &ContactEvent,
    a: Option<ModuleOwned>,
    b: Option<ModuleOwned>,
) -> Vec<(ModuleOwned, bool)> {
    let mut out = Vec::with_capacity(2);
    if event.a_reports
        && let Some(a) = a
    {
        out.push((a, true));
    }
    if event.b_reports
        && let Some(b) = b
        && !out.iter().any(|(owner, _)| owner.module == b.module)
    {
        out.push((b, false));
    }
    out
}

/// One physics step's events, with the owners of colliders removed before
/// it.
struct Tick {
    events: Vec<ContactEvent>,
    removed: EntityHashMap<(ModuleOwned, u64)>,
}

/// The last physics step's events, once per step: None without physics, or
/// if this step's events were already taken.
fn take_tick(world: &mut World) -> Option<Tick> {
    let physics = world.get_resource::<PhysicsWorld>()?;
    let step = physics.steps();
    let events = physics.contact_events().to_vec();
    let dropped = physics.contact_events_dropped();
    let mut routing = world.get_resource_mut::<ContactRouting>()?;
    if routing.last_step == Some(step) {
        return None;
    }
    routing.last_step = Some(step);
    // owners of colliders removed before this step, whose stops are in it;
    // ones removed since stay for the next
    let removed = std::mem::take(&mut routing.removed);
    routing.removed = removed
        .iter()
        .filter(|(_, (_, at))| *at >= step)
        .map(|(entity, owner)| (*entity, *owner))
        .collect();
    if dropped > 0 {
        tracing::warn!(
            "Physics dropped {dropped} contact events this tick, modules won't see them"
        );
    }
    Some(Tick { events, removed })
}

/// Queues `tick`'s events for the `modules` they are about. A module not in
/// `modules` (poisoned, or without the notice export) gets nothing, and no
/// read-only handles are handed out for it.
fn route_events(world: &mut World, tick: &Tick, modules: &mut [&mut HostState]) {
    for event in &tick.events {
        let a = owner(world, &tick.removed, event.a);
        let b = owner(world, &tick.removed, event.b);
        for (this, this_is_a) in recipients(event, a, b) {
            let Some(state) = modules.iter_mut().find(|s| s.id == this.module) else {
                continue;
            };
            let HostState {
                id,
                handles,
                contacts,
                ..
            } = &mut **state;
            let (other, other_owner) = if this_is_a {
                (event.b, b)
            } else {
                (event.a, a)
            };
            let other = other_handle(world, *id, handles, other, other_owner);
            contacts.push(abi_event(event, this_is_a, this.handle, other));
        }
    }
}

/// Queues the last physics step's events for `modules`, as
/// [`route_contacts`] does for loaded modules. For tests and tools that
/// drive module states by hand.
pub fn route_tick(world: &mut World, modules: &mut [&mut HostState]) {
    if let Some(tick) = take_tick(world) {
        route_events(world, &tick, modules);
    }
}

/// Queues the last physics step's events for the loaded modules they are about:
/// live ones that export the contact notice buffer.
///
/// Does nothing without physics, or if this step's events were already routed.
pub fn route_contacts(world: &mut World) {
    let Some(tick) = take_tick(world) else {
        return;
    };
    if tick.events.is_empty() {
        return;
    }
    world.resource_scope(|world, mut sandbox: Mut<RuntimeSandboxResource>| {
        let mut modules: Vec<&mut HostState> = Vec::new();
        for module in sandbox.instances.iter_mut().filter(|m| !m.poisoned) {
            let instance = module.instance;
            if instance
                .get_export(&mut module.store, endpoints::CONTACT_NOTICES_PTR_ENDPOINT)
                .is_some()
            {
                modules.push(module.store.data_mut());
            }
        }
        route_events(world, &tick, &mut modules);
    });
}

/// The guest's contact notice buffer couldn't be written.
#[derive(Debug, Snafu)]
pub enum WriteContactsError {
    /// contact notices `start`..`end` are out of guest memory bounds
    /// (`memory_len` bytes)
    #[snafu(display(
        "contact notices {start}..{end} are out of guest memory bounds ({memory_len} bytes)"
    ))]
    ContactsOutOfBounds {
        /// start of the range, in bytes
        start: usize,
        /// end of the range, in bytes
        end: usize,
        /// the guest memory's length in bytes
        memory_len: usize,
    },
}

/// Writes `notices` at `ptr` in guest `memory`.
///
/// # Errors
///
/// Returns a [`WriteContactsError`] saying what failed.
pub fn write_contacts(
    memory: &mut [u8],
    ptr: u32,
    notices: &ContactNotices,
) -> Result<(), WriteContactsError> {
    let start = ptr as usize;
    let end = start.saturating_add(CONTACT_NOTICES_LEN);
    let memory_len = memory.len();
    ensure!(
        end <= memory_len,
        ContactsOutOfBoundsSnafu {
            start,
            end,
            memory_len,
        }
    );
    if let Some(dst) = memory.get_mut(start..end) {
        dst.copy_from_slice(bytemuck::bytes_of(notices));
    }
    Ok(())
}

/// Writes the next batch of contact notices into the guest. A guest without
/// the export can't read them, so its queue is dropped; one whose export
/// fails or whose buffer is out of bounds keeps them queued.
pub(crate) fn write_contact_notices(
    instance: &wasmtime::Instance,
    store: &mut wasmtime::Store<HostState>,
) {
    let ptr = if let Ok(func) =
        instance.get_typed_func::<(), i32>(&mut *store, endpoints::CONTACT_NOTICES_PTR_ENDPOINT)
    {
        match func.call(&mut *store, ()) {
            Ok(ptr) => ptr.cast_unsigned(),
            Err(e) => {
                tracing::error!(
                    "guest contact notices export `{}` failed, keeping its notices queued: {:?}",
                    endpoints::CONTACT_NOTICES_PTR_ENDPOINT,
                    e
                );
                return;
            }
        }
    } else {
        store.data_mut().contacts = ContactQueue::default();
        return;
    };
    let Some(memory) = instance.get_memory(&mut *store, "memory") else {
        return;
    };
    let (data, state) = memory.data_and_store_mut(&mut *store);
    let batch = state.contacts.take_batch();
    if let Err(e) = write_contacts(data, ptr, &batch) {
        state.contacts.restore(&batch);
        tracing::warn!(
            "Failed to write the guest's contact notices, keeping them queued: {}",
            snafu::Report::from_error(&e)
        );
    }
}
