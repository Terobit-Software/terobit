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
use snafu::{Snafu, ensure};
use terobit_v1_abi::{
    handles::Handle,
    notices::{DESPAWN_NOTICE_CAPACITY, DESPAWN_NOTICES_LEN, DespawnNotices},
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
    pub module: ModuleId,
    pub handle: Handle,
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
pub fn on_module_owned_removed(
    event: On<Remove<ModuleOwned>>,
    owned: Query<&ModuleOwned>,
    log: Option<ResMut<ModuleDespawnLog>>,
) {
    let entity = event.entity;
    let Ok(owned) = owned.get(entity) else {
        return;
    };
    match log {
        Some(mut log) => log
            .0
            .entry(owned.module)
            .or_default()
            .push((owned.handle, entity)),
        None => tracing::warn!(
            "Module entity {entity} was removed but there is no despawn log, its handle stays bound until the module names it"
        ),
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

    pub fn len(&self) -> usize {
        self.0.len()
    }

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
        notices.count = n as u32;
        notices.overflow = u32::from(!self.0.is_empty());
        notices
    }

    /// Puts a batch back at the front, oldest first, e.g. after it couldn't be
    /// written to the guest.
    pub fn restore(&mut self, notices: &DespawnNotices) {
        let n = (notices.count as usize).min(DESPAWN_NOTICE_CAPACITY);
        for handle in notices.handles[..n].iter().rev() {
            self.0.push_front(*handle);
        }
    }
}

/// Frees `handle`'s slot and queues a notice, if it is still bound to
/// `entity`. Anything else (already freed by the module's own despawn, stale,
/// rebound) is ignored.
pub fn notice_gone(
    table: &mut HandleTable,
    notices: &mut NoticeQueue,
    handle: Handle,
    entity: Entity,
) {
    if table.state(handle) != Some(SlotState::Bound(entity)) {
        return;
    }
    match table.free_bound(handle) {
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
    #[snafu(display(
        "despawn notices {start}..{end} are out of guest memory bounds ({memory_len} bytes)"
    ))]
    OutOfBounds {
        start: usize,
        end: usize,
        memory_len: usize,
    },
}

/// Writes `notices` at `ptr` in guest `memory`.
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
