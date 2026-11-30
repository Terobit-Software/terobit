//! Checks a whole command buffer before any of it is applied.
//!
//! [`Planner`] walks the records in order, decoding each into a [`Step`] and
//! tracking every handle it touches in an overlay over the real
//! [`HandleTable`], so a `SPAWN` then a `DESPAWN` of the same handle checks
//! out. Nothing in the world or the table changes while planning. If every
//! record checks out, [`apply`] runs the steps in order.

use std::collections::HashMap;

use bevy::ecs::{entity::Entity, world::World};
use snafu::Snafu;
use terobit_v1_abi::{
    commands::{
        CommandStatus, Opcode, STATUS_BAD_COMPONENT, STATUS_BAD_PAYLOAD, STATUS_ENTITY_GONE,
        STATUS_STALE_HANDLE, STATUS_UNKNOWN_COMPONENT, STATUS_UNKNOWN_HANDLE,
        STATUS_UNKNOWN_OPCODE, STATUS_WRONG_HANDLE_STATE,
    },
    handles::{HANDLE_LEN, Handle},
};

use crate::{
    commands::util::decode_components::{ComponentKind, DecodeComponentsError, Decoded},
    handles::{HandleError, HandleTable, SlotState},
    owned::{ScriptId, ScriptOwned},
};

/// One checked record, ready to apply.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Spawn {
        handle: Handle,
        components: Vec<Decoded>,
    },
    Despawn {
        handle: Handle,
    },
    Insert {
        handle: Handle,
        components: Vec<Decoded>,
    },
    Remove {
        handle: Handle,
        ids: Vec<ComponentKind>,
    },
}

/// Why a record was rejected. Rejecting one record rejects its whole buffer.
#[derive(Debug, Snafu)]
#[snafu(visibility(pub(crate)))]
pub enum RecordError {
    #[snafu(display("unknown opcode {opcode}"))]
    UnknownOpcode { opcode: Opcode },

    #[snafu(display("payload is {len} bytes, too short to hold a {HANDLE_LEN} byte handle"))]
    MissingHandle { len: usize },

    #[snafu(display(
        "despawn payload is {len} bytes, expected exactly a {HANDLE_LEN} byte handle"
    ))]
    WrongLength { len: usize },

    #[snafu(display("names handle {{ slot: {slot}, generation: {generation} }}"))]
    BadHandle {
        slot: u32,
        generation: u32,
        source: HandleError,
    },

    #[snafu(display(
        "handle {{ slot: {slot}, generation: {generation} }} is {state} at this point in the buffer, expected it to be {expected}"
    ))]
    WrongState {
        slot: u32,
        generation: u32,
        state: &'static str,
        expected: &'static str,
    },

    #[snafu(display(
        "handle {{ slot: {slot}, generation: {generation} }} is bound to {entity}, which no longer exists"
    ))]
    EntityGone {
        slot: u32,
        generation: u32,
        entity: Entity,
    },

    #[snafu(display("bad component list"))]
    BadComponents { source: DecodeComponentsError },
}

impl RecordError {
    /// The `STATUS_*` code the guest sees.
    pub fn code(&self) -> u32 {
        match self {
            RecordError::UnknownOpcode { .. } => STATUS_UNKNOWN_OPCODE,
            RecordError::MissingHandle { .. } | RecordError::WrongLength { .. } => {
                STATUS_BAD_PAYLOAD
            }
            RecordError::BadHandle { source, .. } => match source {
                HandleError::UnknownSlot { .. } => STATUS_UNKNOWN_HANDLE,
                HandleError::StaleGeneration { .. } => STATUS_STALE_HANDLE,
                HandleError::WrongState { .. }
                | HandleError::CapReached { .. }
                | HandleError::SlotSpaceExhausted => STATUS_WRONG_HANDLE_STATE,
            },
            RecordError::WrongState { .. } => STATUS_WRONG_HANDLE_STATE,
            RecordError::EntityGone { .. } => STATUS_ENTITY_GONE,
            RecordError::BadComponents { source } => match source {
                DecodeComponentsError::UnknownComponent { .. } => STATUS_UNKNOWN_COMPONENT,
                DecodeComponentsError::MalformedIds { .. } => STATUS_BAD_PAYLOAD,
                _ => STATUS_BAD_COMPONENT,
            },
        }
    }

    /// The status for this error at record `index` with `opcode`.
    pub fn status(&self, index: usize, opcode: Opcode) -> CommandStatus {
        CommandStatus {
            code: self.code(),
            record: u32::try_from(index).unwrap_or(u32::MAX - 1),
            opcode,
        }
    }
}

/// A slot's state as of the record being planned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Table(SlotState),
    /// Spawned earlier in this buffer.
    Spawned,
    /// Despawned earlier in this buffer.
    Freed,
}

impl View {
    fn name(self) -> &'static str {
        match self {
            View::Table(state) => state.name(),
            View::Spawned => "spawned earlier in the buffer",
            View::Freed => "despawned earlier in the buffer",
        }
    }
}

/// Checks records against the table and the world without changing either.
pub struct Planner<'a> {
    table: &'a HandleTable,
    world: &'a World,
    // slot -> (generation, state) for slots this buffer changed
    overlay: HashMap<u32, (u32, View)>,
    gone: Vec<(Handle, Entity)>,
}

impl<'a> Planner<'a> {
    pub fn new(table: &'a HandleTable, world: &'a World) -> Self {
        Self {
            table,
            world,
            overlay: HashMap::new(),
            gone: Vec::new(),
        }
    }

    /// Bound handles found pointing at entities that no longer exist. Freed
    /// lazily by the caller, see [`crate::owned::notice_gone`].
    pub fn gone(&self) -> &[(Handle, Entity)] {
        &self.gone
    }

    fn view(&self, handle: Handle) -> Result<View, RecordError> {
        let bad = |source| RecordError::BadHandle {
            slot: handle.slot,
            generation: handle.generation,
            source,
        };
        match self.overlay.get(&handle.slot) {
            Some((generation, view)) if *generation == handle.generation => Ok(*view),
            Some((generation, _)) => Err(bad(HandleError::StaleGeneration {
                slot: handle.slot,
                got: handle.generation,
                current: *generation,
            })),
            None => self.table.check(handle).map(View::Table).map_err(bad),
        }
    }

    fn wrong(handle: Handle, view: View, expected: &'static str) -> RecordError {
        RecordError::WrongState {
            slot: handle.slot,
            generation: handle.generation,
            state: view.name(),
            expected,
        }
    }

    /// A `SPAWN` of `handle`: it must be taken from the pool and not bound.
    pub fn spawn(&mut self, handle: Handle) -> Result<(), RecordError> {
        match self.view(handle)? {
            View::Table(SlotState::Reserved) => {
                self.overlay
                    .insert(handle.slot, (handle.generation, View::Spawned));
                Ok(())
            }
            view => Err(Self::wrong(handle, view, "taken from the pool")),
        }
    }

    /// A `DESPAWN` of `handle`: it must be bound, or spawned earlier in the
    /// buffer. A bound entity that is already gone is fine; its slot is freed.
    pub fn despawn(&mut self, handle: Handle) -> Result<(), RecordError> {
        match self.view(handle)? {
            View::Spawned => {}
            View::Table(SlotState::Bound(entity)) => {
                if self.world.get_entity(entity).is_err() {
                    self.gone.push((handle, entity));
                }
            }
            view => return Err(Self::wrong(handle, view, "bound")),
        }
        let freed = match handle.generation.checked_add(1) {
            Some(generation) => (generation, View::Freed),
            None => (handle.generation, View::Table(SlotState::Retired)),
        };
        self.overlay.insert(handle.slot, freed);
        Ok(())
    }

    /// An `INSERT` or `REMOVE` on `handle`: it must be bound to an entity that
    /// still exists, or spawned earlier in the buffer.
    pub fn live(&mut self, handle: Handle) -> Result<(), RecordError> {
        match self.view(handle)? {
            View::Spawned => Ok(()),
            View::Table(SlotState::Bound(entity)) => {
                if self.world.get_entity(entity).is_ok() {
                    Ok(())
                } else {
                    self.gone.push((handle, entity));
                    Err(RecordError::EntityGone {
                        slot: handle.slot,
                        generation: handle.generation,
                        entity,
                    })
                }
            }
            view => Err(Self::wrong(handle, view, "bound")),
        }
    }
}

/// Splits a payload into its leading handle and the rest.
pub fn split_handle(payload: &[u8]) -> Result<(Handle, &[u8]), RecordError> {
    match payload.split_first_chunk::<HANDLE_LEN>() {
        Some((handle, rest)) => Ok((Handle::from_le_bytes(*handle), rest)),
        None => Err(RecordError::MissingHandle { len: payload.len() }),
    }
}

/// Applies checked steps in order. Every step was checked, so a failure here
/// is a host bug; it is logged and the step skipped.
pub fn apply(world: &mut World, script: ScriptId, table: &mut HandleTable, steps: Vec<Step>) {
    for step in steps {
        match step {
            Step::Spawn { handle, components } => {
                let spawned =
                    table.bind_with(handle, || world.spawn(ScriptOwned { script, handle }).id());
                match spawned {
                    Ok(entity) => insert_all(world, entity, components),
                    Err(e) => tracing::error!(
                        "Checked spawn failed to bind, skipping it: {}",
                        snafu::Report::from_error(&e)
                    ),
                }
            }
            Step::Despawn { handle } => match table.free_bound(handle) {
                // freed first, so the removal observer's log entry is stale
                // and produces no notice
                Ok(entity) => {
                    if let Err(e) = world.try_despawn(entity) {
                        tracing::debug!(
                            "Guest despawned handle {{ slot: {}, generation: {} }}, but its entity was already gone, the slot is freed anyway: {}",
                            handle.slot,
                            handle.generation,
                            e
                        );
                    }
                }
                Err(e) => tracing::error!(
                    "Checked despawn failed to free its slot, skipping it: {}",
                    snafu::Report::from_error(&e)
                ),
            },
            Step::Insert { handle, components } => match table.bound(handle) {
                Ok(entity) => insert_all(world, entity, components),
                Err(e) => tracing::error!(
                    "Checked insert names an unbound handle, skipping it: {}",
                    snafu::Report::from_error(&e)
                ),
            },
            Step::Remove { handle, ids } => {
                let entity = match table.bound(handle) {
                    Ok(entity) => entity,
                    Err(e) => {
                        tracing::error!(
                            "Checked remove names an unbound handle, skipping it: {}",
                            snafu::Report::from_error(&e)
                        );
                        continue;
                    }
                };
                match world.get_entity_mut(entity) {
                    Ok(mut entity) => {
                        for id in ids {
                            id.remove(&mut entity);
                        }
                    }
                    Err(e) => tracing::error!("Checked remove's entity is gone, skipping it: {e}"),
                }
            }
        }
    }
}

fn insert_all(world: &mut World, entity: Entity, components: Vec<Decoded>) {
    match world.get_entity_mut(entity) {
        Ok(mut entity) => {
            for component in components {
                component.insert(&mut entity);
            }
        }
        Err(e) => tracing::error!("Checked insert's entity is gone, skipping it: {e}"),
    }
}
