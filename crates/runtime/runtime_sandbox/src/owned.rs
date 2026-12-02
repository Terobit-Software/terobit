//! Which module owns which entity, and despawn notices (see
//! `terobit_v1_abi::notices`).
//!
//! Every entity a module spawns gets a [`ModuleOwned`] marker. When the marker
//! is removed, by a despawn or otherwise, [`on_module_owned_removed`] logs it
//! in [`ModuleDespawnLog`]. Before applying commands and before each stage the
//! host drains that log for the module ([`drain_despawns`]): a handle still
//! bound to the logged entity has its slot freed and a notice queued. A
//! module's own `DESPAWN` frees the slot before despawning, so its log entry
//! no longer matches and produces no notice.
//!
//! Read-only handles to entities a module doesn't own (physics query hits)
//! use the same path. The entity gets a [`ForeignHeld`] marker listing every
//! module holding a handle to it; when it is despawned,
//! [`on_foreign_held_removed`] logs each holder's handle in
//! [`ModuleDespawnLog`], and the holders get a notice like for their own
//! entities. A module that releases its handle takes itself off the list
//! first, so it gets no notice.

use std::{
    collections::{HashMap, VecDeque},
    sync::atomic::{AtomicU32, Ordering},
};

use bevy::ecs::{
    component::Component,
    entity::Entity,
    lifecycle::Remove,
    observer::On,
    resource::Resource,
    system::{Query, ResMut},
    world::World,
};
use runtime_consts::sandbox::MAX_MODULE_HANDLES;
use snafu::{ensure, Snafu};
use terobit_v1_abi::{
    handles::Handle,
    notices::{DespawnNotices, DESPAWN_NOTICES_LEN, DESPAWN_NOTICE_CAPACITY},
};

use crate::handles::{HandleTable, SlotState};

/// Identifies one loaded module for the life of the process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ModuleId(pub u32);

impl ModuleId {
    /// A fresh id, never handed out before.
    pub(crate) fn next() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// Marks an entity a module spawned, and the handle it is bound to.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModuleOwned {
    /// the module that spawned it
    pub module: ModuleId,
    /// the handle it is bound to in that module's table
    pub handle: Handle,
}

/// Every module holding a read-only handle to this entity, which it doesn't
/// own. Added by the first query hit that hands one out, taken off by the
/// last release. Never seen by modules.
#[derive(Component, Debug, Clone, Default, PartialEq, Eq)]
pub struct ForeignHeld(pub Vec<(ModuleId, Handle)>);

impl ForeignHeld {
    /// Notes that `module` holds `handle` to this entity, once.
    pub fn add(&mut self, module: ModuleId, handle: Handle) {
        if !self.0.contains(&(module, handle)) {
            self.0.push((module, handle));
        }
    }

    /// Takes `module`'s `handle` off the list.
    pub fn remove(&mut self, module: ModuleId, handle: Handle) {
        self.0.retain(|held| *held != (module, handle));
    }
}

/// Logs every holder's handle when an entity loses its [`ForeignHeld`] marker,
/// which is only by despawning it or by the last release (which empties the
/// list first).
///
/// The holders' slots are freed and noticed when they next drain the log.
#[allow(
    clippy::needless_pass_by_value,
    reason = "bevy system params are taken by value"
)]
pub fn on_foreign_held_removed(
    event: On<Remove<ForeignHeld>>,
    held: Query<&ForeignHeld>,
    log: Option<ResMut<ModuleDespawnLog>>,
) {
    let entity = event.entity;
    let Ok(held) = held.get(entity) else {
        return;
    };
    if held.0.is_empty() {
        return;
    }
    if let Some(mut log) = log {
        for (module, handle) in &held.0 {
            log.0.entry(*module).or_default().push((*handle, entity));
        }
    } else {
        tracing::warn!(
            "Entity {entity} that modules hold read-only handles to was removed but there is no despawn log, their handles stay until they release them"
        );
    }
}

/// Entities that lost their [`ModuleOwned`] marker since the host last looked,
/// per module.
#[derive(Resource, Debug, Default)]
pub struct ModuleDespawnLog(HashMap<ModuleId, Vec<(Handle, Entity)>>);

impl ModuleDespawnLog {
    /// Takes everything logged for `module`.
    pub fn take(&mut self, module: ModuleId) -> Vec<(Handle, Entity)> {
        self.0.remove(&module).unwrap_or_default()
    }

    /// Drops everything logged for modules `keep` rejects, e.g. poisoned ones.
    pub fn retain(&mut self, mut keep: impl FnMut(ModuleId) -> bool) {
        self.0.retain(|module, _| keep(*module));
    }
}

/// Logs an entity losing its [`ModuleOwned`] marker. Runs on every removal of
/// the marker, despawns included, so nothing scans the world per frame.
#[allow(
    clippy::needless_pass_by_value,
    reason = "bevy system params are taken by value"
)]
pub fn on_module_owned_removed(
    event: On<Remove<ModuleOwned>>,
    owned: Query<&ModuleOwned>,
    log: Option<ResMut<ModuleDespawnLog>>,
) {
    let entity = event.entity;
    let Ok(owned) = owned.get(entity) else {
        return;
    };
    if let Some(mut log) = log {
        log.0
            .entry(owned.module)
            .or_default()
            .push((owned.handle, entity));
    } else {
        tracing::warn!(
            "Module entity {entity} was removed but there is no despawn log, its handle stays bound until the module names it"
        );
    }
}

/// Handles queued for one module's despawn notices, oldest first.
///
/// Holds at most [`MAX_MODULE_HANDLES`]; past that the oldest are dropped
/// with a warning. Each notice is for a freed slot, so this only fills if the
/// module never runs a stage to read them.
#[derive(Debug, Default)]
pub struct NoticeQueue(VecDeque<Handle>);

impl NoticeQueue {
    /// queues a notice for `handle`, dropping the oldest past
    /// `MAX_MODULE_HANDLES`
    pub fn push(&mut self, handle: Handle) {
        if self.0.len() >= MAX_MODULE_HANDLES as usize {
            self.0.pop_front();
            tracing::warn!(
                "Module has {} despawn notices it hasn't read, dropping the oldest. It never runs a stage that would receive them",
                MAX_MODULE_HANDLES
            );
        }
        self.0.push_back(handle);
    }

    /// Queued handles, oldest first.
    pub fn iter(&self) -> impl Iterator<Item = &Handle> {
        self.0.iter()
    }

    /// how many notices are queued
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// whether no notices are queued
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Takes up to [`DESPAWN_NOTICE_CAPACITY`] handles into a buffer, setting
    /// `overflow` if more stay queued.
    pub fn take_batch(&mut self) -> DespawnNotices {
        let mut notices = DespawnNotices::EMPTY;
        let n = self.0.len().min(DESPAWN_NOTICE_CAPACITY);
        for (slot, handle) in notices.handles.iter_mut().zip(self.0.drain(..n)) {
            *slot = handle;
        }
        notices.count = crate::abi::u32_of(n);
        notices.overflow = u32::from(!self.0.is_empty());
        notices
    }

    /// Puts a batch back at the front, oldest first, e.g. after it couldn't be
    /// written to the guest.
    pub fn restore(&mut self, notices: &DespawnNotices) {
        let n = (notices.count as usize).min(DESPAWN_NOTICE_CAPACITY);
        for handle in notices.handles.iter().take(n).rev() {
            self.0.push_front(*handle);
        }
    }
}

/// Frees `handle`'s slot and queues a notice, if it is still bound to `entity`,
/// or still a read-only handle to it.
///
/// Anything else (already freed by the module's own despawn or release, stale,
/// rebound) is ignored.
pub fn notice_gone(
    table: &mut HandleTable,
    notices: &mut NoticeQueue,
    handle: Handle,
    entity: Entity,
) {
    let state = table.state(handle);
    if state != Some(SlotState::Bound(entity)) && state != Some(SlotState::Foreign(entity)) {
        return;
    }
    match table.free(handle) {
        Ok(_) => notices.push(handle),
        Err(e) => tracing::error!(
            "Failed to free the slot of a despawned module entity: {}",
            snafu::Report::from_error(&e)
        ),
    }
}

/// Drains `module`'s entries from the world's [`ModuleDespawnLog`] into its
/// table and notice queue.
pub fn drain_despawns(
    world: &mut World,
    module: ModuleId,
    table: &mut HandleTable,
    notices: &mut NoticeQueue,
) {
    let Some(mut log) = world.get_resource_mut::<ModuleDespawnLog>() else {
        return;
    };
    for (handle, entity) in log.take(module) {
        notice_gone(table, notices, handle, entity);
    }
}

/// The guest's despawn notice buffer couldn't be written.
#[derive(Debug, Snafu)]
pub enum WriteNoticesError {
    /// despawn notices `start`..`end` are out of guest memory bounds
    /// (`memory_len` bytes)
    #[snafu(display(
        "despawn notices {start}..{end} are out of guest memory bounds ({memory_len} bytes)"
    ))]
    OutOfBounds {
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
/// Returns a [`WriteNoticesError`] saying what failed.
pub fn write_notices(
    memory: &mut [u8],
    ptr: u32,
    notices: &DespawnNotices,
) -> Result<(), WriteNoticesError> {
    let start = ptr as usize;
    let end = start.saturating_add(DESPAWN_NOTICES_LEN);
    let memory_len = memory.len();
    ensure!(
        end <= memory_len,
        OutOfBoundsSnafu {
            start,
            end,
            memory_len,
        }
    );
    let bytes = bytemuck::bytes_of(notices);
    if let Some(dst) = memory.get_mut(start..end) {
        dst.copy_from_slice(bytes);
    }
    Ok(())
}
