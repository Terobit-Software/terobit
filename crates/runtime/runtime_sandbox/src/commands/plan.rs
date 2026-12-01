//! Checks a whole command buffer before any of it is applied.
//!
//! [`Planner`] walks the records in order, decoding each into a [`Step`] and
//! tracking every handle it touches in an overlay over the real
//! [`HandleTable`], so a `SPAWN` then a `DESPAWN` of the same handle checks
//! out. Nothing in the world or the table changes while planning. If every
//! record checks out, [`apply`] runs the steps in order.
//!
//! It also counts the rigid bodies and colliders the module, and all modules
//! together, would own after each record, and rejects the record that
//! crosses `MAX_MODULE_BODIES` or `MAX_MODULE_COLLIDERS`, or
//! `MAX_WORLD_MODULE_BODIES` or `MAX_WORLD_MODULE_COLLIDERS`.

use std::collections::HashMap;

use bevy::ecs::{component::Component, entity::Entity, query::With, world::World};
use runtime_consts::physics::{
    MAX_MODULE_BODIES, MAX_MODULE_COLLIDERS, MAX_WORLD_MODULE_BODIES, MAX_WORLD_MODULE_COLLIDERS,
};
use runtime_physics::{PhysicsBody, PhysicsCollider};
use snafu::Snafu;
use terobit_v1_abi::{
    commands::{
        CommandStatus, Opcode, STATUS_BAD_COMPONENT, STATUS_BAD_PAYLOAD, STATUS_ENTITY_GONE,
        STATUS_LIMIT_REACHED, STATUS_READ_ONLY_HANDLE, STATUS_STALE_HANDLE,
        STATUS_UNKNOWN_COMPONENT, STATUS_UNKNOWN_HANDLE, STATUS_UNKNOWN_OPCODE,
        STATUS_WRONG_HANDLE_STATE,
    },
    handles::{Handle, HANDLE_LEN},
};

use crate::{
    commands::util::decode_components::{ComponentKind, DecodeComponentsError, Decoded},
    handles::{HandleError, HandleTable, SlotState},
    owned::{ModuleId, ModuleOwned},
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
    /// unknown opcode `opcode`
    #[snafu(display("unknown opcode {opcode}"))]
    UnknownOpcode {
        /// the command's opcode
        opcode: Opcode,
    },

    /// payload is `len` bytes, too short to hold a `HANDLE_LEN` byte handle
    #[snafu(display("payload is {len} bytes, too short to hold a {HANDLE_LEN} byte handle"))]
    MissingHandle {
        /// length in bytes
        len: usize,
    },

    /// despawn payload is `len` bytes, expected exactly a `HANDLE_LEN` byte
    /// handle
    #[snafu(display(
        "despawn payload is {len} bytes, expected exactly a {HANDLE_LEN} byte handle"
    ))]
    WrongLength {
        /// length in bytes
        len: usize,
    },

    /// names handle {{ slot: `slot`, generation: `generation` }}
    #[snafu(display("names handle {{ slot: {slot}, generation: {generation} }}"))]
    BadHandle {
        /// the slot involved
        slot: u32,
        /// the handle's generation
        generation: u32,
        /// the error underneath
        source: HandleError,
    },

    /// handle {{ slot: `slot`, generation: `generation` }} is `state` at this
    /// point in the buffer, expected it to be `expected`
    #[snafu(display(
        "handle {{ slot: {slot}, generation: {generation} }} is {state} at this point in the buffer, expected it to be {expected}"
    ))]
    WrongState {
        /// the slot involved
        slot: u32,
        /// the handle's generation
        generation: u32,
        /// the state found
        state: &'static str,
        /// what was expected
        expected: &'static str,
    },

    /// handle {{ slot: `slot`, generation: `generation` }} is bound to
    /// `entity`, which no longer exists
    #[snafu(display(
        "handle {{ slot: {slot}, generation: {generation} }} is bound to {entity}, which no longer exists"
    ))]
    EntityGone {
        /// the slot involved
        slot: u32,
        /// the handle's generation
        generation: u32,
        /// the entity involved
        entity: Entity,
    },

    /// bad component list
    #[snafu(display("bad component list"))]
    BadComponents {
        /// the error underneath
        source: DecodeComponentsError,
    },

    /// handle {{ slot: `slot`, generation: `generation` }} is a read-only
    /// handle to an entity the module doesn't own
    #[snafu(display(
        "handle {{ slot: {slot}, generation: {generation} }} is a read-only handle to an entity the module doesn't own"
    ))]
    ReadOnly {
        /// the slot involved
        slot: u32,
        /// the handle's generation
        generation: u32,
    },

    /// the module would own more than `cap` `what`: `had` before this buffer,
    /// `more` more by this record
    #[snafu(display(
        "the module would own more than {cap} {what}: {had} before this buffer, {more} more by this record"
    ))]
    LimitReached {
        /// what was being read or allocated
        what: &'static str,
        /// the most allowed
        cap: u32,
        /// how many were held before
        had: u32,
        /// how many more the batch asked for
        more: i64,
    },

    /// all modules together would own more than `cap` `what`: `had` before this
    /// buffer, `more` more by this record
    #[snafu(display(
        "all modules together would own more than {cap} {what}: {had} before this buffer, {more} more by this record"
    ))]
    WorldLimitReached {
        /// what was being read or allocated
        what: &'static str,
        /// the most allowed
        cap: u32,
        /// how many were held before
        had: u32,
        /// how many more the batch asked for
        more: i64,
    },
}

impl RecordError {
    /// The `STATUS_*` code the guest sees.
    pub const fn code(&self) -> u32 {
        match self {
            Self::UnknownOpcode { .. } => STATUS_UNKNOWN_OPCODE,
            Self::MissingHandle { .. } | Self::WrongLength { .. } => STATUS_BAD_PAYLOAD,
            Self::BadHandle { source, .. } => match source {
                HandleError::UnknownSlot { .. } => STATUS_UNKNOWN_HANDLE,
                HandleError::StaleGeneration { .. } => STATUS_STALE_HANDLE,
                HandleError::WrongState { .. }
                | HandleError::CapReached { .. }
                | HandleError::SlotSpaceExhausted
                | HandleError::ForeignCapReached { .. } => STATUS_WRONG_HANDLE_STATE,
            },
            Self::WrongState { .. } => STATUS_WRONG_HANDLE_STATE,
            Self::ReadOnly { .. } => STATUS_READ_ONLY_HANDLE,
            Self::EntityGone { .. } => STATUS_ENTITY_GONE,
            Self::LimitReached { .. } | Self::WorldLimitReached { .. } => STATUS_LIMIT_REACHED,
            Self::BadComponents { source } => match source {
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
    const fn name(self) -> &'static str {
        match self {
            Self::Table(state) => state.name(),
            Self::Spawned => "spawned earlier in the buffer",
            Self::Freed => "despawned earlier in the buffer",
        }
    }
}

/// Which capped physics components an entity has, as of the record being
/// planned.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Physics {
    body: bool,
    collider: bool,
}

/// One capped component: what the module, and all modules, had before the
/// buffer (counted the first time the buffer adds one) and how the buffer
/// changes it. A buffer only changes its own module's count, so the world's
/// changes by the same amount.
#[derive(Debug, Default)]
struct Count {
    had: Option<(u32, u32)>,
    change: i64,
}

/// What a [`Count`] counts and its caps.
struct Cap {
    what: &'static str,
    module: u32,
    world: u32,
}

impl Count {
    /// One more, unless that crosses the module's or the world's cap.
    fn add<C: Component>(
        &mut self,
        world: &World,
        module: ModuleId,
        cap: &Cap,
    ) -> Result<(), RecordError> {
        let (had, all) = *self
            .had
            .get_or_insert_with(|| owned_with::<C>(world, module));
        self.change += 1;
        if i64::from(had) + self.change > i64::from(cap.module) {
            return LimitReachedSnafu {
                what: cap.what,
                cap: cap.module,
                had,
                more: self.change,
            }
            .fail();
        }
        if i64::from(all) + self.change > i64::from(cap.world) {
            return WorldLimitReachedSnafu {
                what: cap.what,
                cap: cap.world,
                had: all,
                more: self.change,
            }
            .fail();
        }
        Ok(())
    }
}

/// How many of `module`'s entities have a `C`, and how many of every
/// module's do. One pass over the entities with `C`, only when a buffer adds
/// one.
fn owned_with<C: Component>(world: &World, module: ModuleId) -> (u32, u32) {
    let Some(mut query) = world.try_query_filtered::<&ModuleOwned, With<C>>() else {
        return (0, 0);
    };
    let (mut mine, mut all) = (0usize, 0usize);
    for owned in query.iter(world) {
        all += 1;
        if owned.module == module {
            mine += 1;
        }
    }
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    (count(mine), count(all))
}

/// Checks records against the table and the world without changing either.
pub struct Planner<'a> {
    table: &'a HandleTable,
    world: &'a World,
    module: ModuleId,
    // slot -> (generation, state) for slots this buffer changed
    overlay: HashMap<u32, (u32, View)>,
    gone: Vec<(Handle, Entity)>,
    // slot -> capped components, for slots this buffer changed
    physics: HashMap<u32, Physics>,
    bodies: Count,
    colliders: Count,
}

impl<'a> Planner<'a> {
    pub fn new(table: &'a HandleTable, world: &'a World, module: ModuleId) -> Self {
        Self {
            table,
            world,
            module,
            overlay: HashMap::new(),
            gone: Vec::new(),
            physics: HashMap::new(),
            bodies: Count::default(),
            colliders: Count::default(),
        }
    }

    /// The capped components `handle`'s entity has at this point in the
    /// buffer. Call before the record changes the overlay.
    fn physics_of(&self, handle: Handle) -> Physics {
        if let Some(physics) = self.physics.get(&handle.slot) {
            return *physics;
        }
        match self.table.check(handle) {
            Ok(SlotState::Bound(entity)) => self.world.get_entity(entity).map_or_else(
                |_| Physics::default(),
                |entity| Physics {
                    body: entity.contains::<PhysicsBody>(),
                    collider: entity.contains::<PhysicsCollider>(),
                },
            ),
            _ => Physics::default(),
        }
    }

    /// Counts the bodies and colliders `components` would add to `handle`'s
    /// entity, failing at the first that crosses a cap. Replacing one the
    /// entity already has adds nothing.
    pub fn count_inserts(
        &mut self,
        handle: Handle,
        components: &[Decoded],
    ) -> Result<(), RecordError> {
        let mut physics = self.physics_of(handle);
        for component in components {
            match component {
                Decoded::RigidBody(_) if !physics.body => {
                    self.bodies.add::<PhysicsBody>(
                        self.world,
                        self.module,
                        &Cap {
                            what: "rigid bodies",
                            module: MAX_MODULE_BODIES,
                            world: MAX_WORLD_MODULE_BODIES,
                        },
                    )?;
                    physics.body = true;
                }
                Decoded::Collider(_) if !physics.collider => {
                    self.colliders.add::<PhysicsCollider>(
                        self.world,
                        self.module,
                        &Cap {
                            what: "colliders",
                            module: MAX_MODULE_COLLIDERS,
                            world: MAX_WORLD_MODULE_COLLIDERS,
                        },
                    )?;
                    physics.collider = true;
                }
                _ => {}
            }
        }
        self.physics.insert(handle.slot, physics);
        Ok(())
    }

    /// Uncounts the bodies and colliders `ids` remove from `handle`'s entity.
    pub fn count_removes(&mut self, handle: Handle, ids: &[ComponentKind]) {
        let mut physics = self.physics_of(handle);
        for id in ids {
            match id {
                ComponentKind::RigidBody if physics.body => {
                    self.bodies.change -= 1;
                    physics.body = false;
                }
                ComponentKind::Collider if physics.collider => {
                    self.colliders.change -= 1;
                    physics.collider = false;
                }
                _ => {}
            }
        }
        self.physics.insert(handle.slot, physics);
    }

    /// Uncounts everything on `handle`'s entity, which this record despawns.
    fn count_despawn(&mut self, handle: Handle) {
        let physics = self.physics_of(handle);
        self.bodies.change -= i64::from(physics.body);
        self.colliders.change -= i64::from(physics.collider);
        self.physics.insert(handle.slot, Physics::default());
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

    /// The error for a record that found `handle` in `view`. A foreign
    /// handle is never in the state a command needs, and gets its own error.
    const fn wrong(handle: Handle, view: View, expected: &'static str) -> RecordError {
        if let View::Table(SlotState::Foreign(_)) = view {
            return RecordError::ReadOnly {
                slot: handle.slot,
                generation: handle.generation,
            };
        }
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
                self.physics.insert(handle.slot, Physics::default());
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
        self.count_despawn(handle);
        let freed = handle.generation.checked_add(1).map_or(
            (handle.generation, View::Table(SlotState::Retired)),
            |generation| (generation, View::Freed),
        );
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
pub const fn split_handle(payload: &[u8]) -> Result<(Handle, &[u8]), RecordError> {
    match payload.split_first_chunk::<HANDLE_LEN>() {
        Some((handle, rest)) => Ok((Handle::from_le_bytes(*handle), rest)),
        None => Err(RecordError::MissingHandle { len: payload.len() }),
    }
}

/// Applies checked steps in order. Every step was checked, so a failure here
/// is a host bug; it is logged and the step skipped.
pub fn apply(world: &mut World, module: ModuleId, table: &mut HandleTable, steps: Vec<Step>) {
    for step in steps {
        match step {
            Step::Spawn { handle, components } => {
                let spawned =
                    table.bind_with(handle, || world.spawn(ModuleOwned { module, handle }).id());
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
