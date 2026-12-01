//! Host side of per-module entity handles (see `terobit_v1_abi::handles`).
//!
//! Each module has its own [`HandleTable`] mapping its slots to Bevy entities.
//! The host owns slot allocation: it reserves slots into the guest's pool, and
//! a spawn may only bind a slot the guest has taken from it.
//!
//! A slot can also be a read-only handle to an entity the module doesn't own
//! ([`SlotState::Foreign`]), handed out for physics query hits. Each foreign
//! entity gets at most one slot per module, so the same entity always comes
//! back with the same handle until it despawns or the module releases it.

use bevy::ecs::entity::{Entity, EntityHashMap};
use bevy::ecs::world::World;
use runtime_consts::sandbox::{MAX_MODULE_FOREIGN_HANDLES, MAX_MODULE_HANDLES};
use snafu::{OptionExt, ResultExt, Snafu, ensure};
use terobit_v1_abi::{
    endpoints,
    handles::{
        HANDLE_LEN, HANDLE_POOL_CAPACITY, HANDLE_POOL_COUNT_OFFSET, HANDLE_POOL_HANDLES_OFFSET,
        HANDLE_POOL_LEN, Handle,
    },
};

use crate::HostState;

#[cfg(test)]
mod tests;

/// Where a slot is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotState {
    /// Unused, can be reserved again on its current generation.
    Free,
    /// Written into the guest's pool, not taken yet.
    Pooled,
    /// Taken by the guest, waiting for a spawn to bind it.
    Reserved,
    /// Bound to a Bevy entity.
    Bound(Entity),
    /// A read-only handle to an entity another module, or the host, owns.
    Foreign(Entity),
    /// Generation hit `u32::MAX`, never reused so handles can't wrap.
    Retired,
}

impl SlotState {
    pub(crate) const fn name(&self) -> &'static str {
        match self {
            Self::Free => "free",
            Self::Pooled => "pooled",
            Self::Reserved => "reserved",
            Self::Bound(_) => "bound",
            Self::Foreign(_) => "a read-only handle to an entity the module doesn't own",
            Self::Retired => "retired",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Slot {
    generation: u32,
    state: SlotState,
}

/// A handle that can't be used for the requested operation.
#[derive(Debug, Snafu)]
pub enum HandleError {
    /// slot `slot` was never handed out, the table has `len` slots
    #[snafu(display("slot {slot} was never handed out, the table has {len} slots"))]
    UnknownSlot {
        /// the slot involved
        slot: u32,
        /// length in bytes
        len: usize,
    },

    /// handle for slot `slot` has generation `got`, but the slot is on
    /// generation `current`
    #[snafu(display(
        "handle for slot {slot} has generation {got}, but the slot is on generation {current}"
    ))]
    StaleGeneration {
        /// the slot involved
        slot: u32,
        /// what was given
        got: u32,
        /// the slot's current generation
        current: u32,
    },

    /// slot `slot` is `state`, expected it to be `expected`
    #[snafu(display("slot {slot} is {state}, expected it to be {expected}"))]
    WrongState {
        /// the slot involved
        slot: u32,
        /// the state found
        state: &'static str,
        /// what was expected
        expected: &'static str,
    },

    /// module already holds the max of `max` live handles
    #[snafu(display("module already holds the max of {max} live handles"))]
    CapReached {
        /// the largest allowed
        max: u32,
    },

    /// module has used every slot index
    #[snafu(display("module has used every slot index"))]
    SlotSpaceExhausted,

    /// module already holds the max of `max` read-only handles
    #[snafu(display("module already holds the max of {max} read-only handles"))]
    ForeignCapReached {
        /// the largest allowed
        max: u32,
    },
}

/// The guest's handle pool couldn't be read or written.
#[derive(Debug, Snafu)]
pub enum PoolError {
    /// handle pool `start`..`end` is out of guest memory bounds (`memory_len`
    /// bytes)
    #[snafu(display(
        "handle pool {start}..{end} is out of guest memory bounds ({memory_len} bytes)"
    ))]
    OutOfBounds {
        /// start of the range, in bytes
        start: usize,
        /// end of the range, in bytes
        end: usize,
        /// the guest memory's length in bytes
        memory_len: usize,
    },

    /// guest handle pool count is `count`, but the host only gave it `held`
    /// handles
    #[snafu(display(
        "guest handle pool count is {count}, but the host only gave it {held} handles"
    ))]
    BadCount {
        /// the count given
        count: u32,
        /// how many are held
        held: usize,
    },
}

/// The guest's handle pool couldn't be located at load.
#[derive(Debug, Snafu)]
pub enum PoolInitError {
    /// guest handle pool export `endpoints::HANDLE_POOL_PTR_ENDPOINT` failed
    #[snafu(display(
        "guest handle pool export `{}` failed",
        endpoints::HANDLE_POOL_PTR_ENDPOINT
    ))]
    PtrExportFailed {
        /// the error underneath
        source: wasmtime::Error,
    },
}

/// One module's slots, free list and host-side copy of its pool.
///
/// At most [`MAX_MODULE_HANDLES`] slots are live (not free or retired) at once.
#[derive(Debug)]
pub struct HandleTable {
    slots: Vec<Slot>,
    free: Vec<u32>,
    live: u32,
    max_live: u32,
    pool: Vec<Handle>,
    pool_ptr: Option<u32>,
    /// foreign entity -> its slot
    foreign: EntityHashMap<u32>,
    max_foreign: u32,
}

impl Default for HandleTable {
    fn default() -> Self {
        Self::with_max_live(MAX_MODULE_HANDLES)
    }
}

impl HandleTable {
    /// A table with a custom live slot cap, for tests.
    pub(crate) fn with_max_live(max_live: u32) -> Self {
        Self {
            slots: Vec::new(),
            free: Vec::new(),
            live: 0,
            max_live,
            pool: Vec::with_capacity(HANDLE_POOL_CAPACITY),
            pool_ptr: None,
            foreign: EntityHashMap::default(),
            max_foreign: MAX_MODULE_FOREIGN_HANDLES,
        }
    }

    /// A table with custom live and foreign slot caps, for tests.
    #[cfg(test)]
    pub(crate) fn with_caps(max_live: u32, max_foreign: u32) -> Self {
        Self {
            max_foreign,
            ..Self::with_max_live(max_live)
        }
    }

    /// Number of read-only handles to entities the module doesn't own.
    #[must_use]
    pub fn foreign_count(&self) -> usize {
        self.foreign.len()
    }

    /// The read-only handle to `entity`, which the module doesn't own: the
    /// one it already has, or a new one. Fails past the foreign cap or the
    /// live slot cap.
    ///
    /// # Errors
    ///
    /// Returns a [`HandleError`] saying what failed.
    pub fn foreign_handle(&mut self, entity: Entity) -> Result<Handle, HandleError> {
        if let Some(&slot) = self.foreign.get(&entity)
            && let Some(entry) = self.slots.get(slot as usize)
            && entry.state == SlotState::Foreign(entity)
        {
            return Ok(Handle {
                slot,
                generation: entry.generation,
            });
        }
        ensure!(
            (self.foreign.len() as u64) < u64::from(self.max_foreign),
            ForeignCapReachedSnafu {
                max: self.max_foreign
            }
        );
        let handle = self.allocate()?;
        self.slot_mut(handle)?.state = SlotState::Foreign(entity);
        self.foreign.insert(entity, handle.slot);
        Ok(handle)
    }

    /// The read-only handle the module already holds to `entity`, if any.
    #[must_use]
    pub fn held_foreign(&self, entity: Entity) -> Option<Handle> {
        let slot = *self.foreign.get(&entity)?;
        let entry = self.slots.get(slot as usize)?;
        (entry.state == SlotState::Foreign(entity)).then_some(Handle {
            slot,
            generation: entry.generation,
        })
    }

    /// The entity a bound or foreign `handle` names. Doesn't check that it
    /// still exists in the world.
    #[must_use]
    pub fn entity_of(&self, handle: Handle) -> Option<Entity> {
        match self.state(handle)? {
            SlotState::Bound(entity) | SlotState::Foreign(entity) => Some(entity),
            _ => None,
        }
    }

    /// Frees a foreign `handle`, returning its entity. Any other state is
    /// rejected and left as is.
    ///
    /// # Errors
    ///
    /// Returns a [`HandleError`] saying what failed.
    pub fn release_foreign(&mut self, handle: Handle) -> Result<Entity, HandleError> {
        let slot = self.slot_mut(handle)?;
        ensure!(
            matches!(slot.state, SlotState::Foreign(_)),
            WrongStateSnafu {
                slot: handle.slot,
                state: slot.state.name(),
                expected: "foreign",
            }
        );
        self.free(handle)?.context(WrongStateSnafu {
            slot: handle.slot,
            state: SlotState::Free.name(),
            expected: "foreign",
        })
    }

    /// Number of slots ever allocated, live or not; every slot index is
    /// below it.
    #[must_use]
    pub const fn slot_count(&self) -> usize {
        self.slots.len()
    }

    /// Number of live slots (pooled, reserved or bound).
    #[must_use]
    pub const fn live(&self) -> u32 {
        self.live
    }

    /// Handles the host believes are in the guest's pool, bottom first.
    #[must_use]
    pub fn pooled(&self) -> &[Handle] {
        &self.pool
    }

    /// State of `handle`'s slot, or `None` if the slot is unknown or on
    /// another generation.
    #[must_use]
    pub fn state(&self, handle: Handle) -> Option<SlotState> {
        self.slots
            .get(handle.slot as usize)
            .filter(|slot| slot.generation == handle.generation)
            .map(|slot| slot.state)
    }

    /// Every slot's generation and state, by slot index, for the fuzzer.
    #[cfg(any(test, feature = "fuzzing"))]
    #[must_use]
    pub fn slots(&self) -> Vec<(u32, SlotState)> {
        self.slots.iter().map(|s| (s.generation, s.state)).collect()
    }

    /// Every bound slot and its entity, in ascending slot order.
    pub fn bound_slots(&self) -> impl Iterator<Item = (Handle, Entity)> + '_ {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(slot, s)| match s.state {
                SlotState::Bound(entity) => Some((
                    Handle {
                        slot: crate::abi::u32_of(slot),
                        generation: s.generation,
                    },
                    entity,
                )),
                _ => None,
            })
    }

    /// The entity `handle` is bound to, if the generation matches and the
    /// entity still exists in `world`.
    pub fn resolve(&self, handle: Handle, world: &World) -> Option<Entity> {
        match self.state(handle)? {
            SlotState::Bound(entity) if world.get_entity(entity).is_ok() => Some(entity),
            _ => None,
        }
    }

    fn allocate(&mut self) -> Result<Handle, HandleError> {
        ensure!(
            self.live < self.max_live,
            CapReachedSnafu { max: self.max_live }
        );

        let slot = if let Some(slot) = self.free.pop() {
            slot
        } else {
            let slot = u32::try_from(self.slots.len())
                .ok()
                .context(SlotSpaceExhaustedSnafu)?;
            self.slots.push(Slot {
                generation: 0,
                state: SlotState::Free,
            });
            slot
        };

        let len = self.slots.len();
        let entry = self
            .slots
            .get_mut(slot as usize)
            .context(UnknownSlotSnafu { slot, len })?;
        entry.state = SlotState::Pooled;
        self.live += 1;

        Ok(Handle {
            slot,
            generation: entry.generation,
        })
    }

    fn slot_mut(&mut self, handle: Handle) -> Result<&mut Slot, HandleError> {
        let len = self.slots.len();
        let slot = self
            .slots
            .get_mut(handle.slot as usize)
            .context(UnknownSlotSnafu {
                slot: handle.slot,
                len,
            })?;
        ensure!(
            slot.generation == handle.generation,
            StaleGenerationSnafu {
                slot: handle.slot,
                got: handle.generation,
                current: slot.generation,
            }
        );
        Ok(slot)
    }

    /// Allocates a slot and binds it to the entity `spawn` creates, skipping
    /// the guest's pool. Only for benches that need far more entities than
    /// the pool hands out at once.
    #[doc(hidden)]
    pub fn bind_fresh(
        &mut self,
        spawn: impl FnOnce(Handle) -> Entity,
    ) -> Result<Handle, HandleError> {
        let handle = self.allocate()?;
        self.slot_mut(handle)?.state = SlotState::Reserved;
        self.bind_with(handle, || spawn(handle))?;
        Ok(handle)
    }

    /// Binds a reserved `handle` to the entity `spawn` creates. `spawn` only
    /// runs if the handle is valid.
    ///
    /// # Errors
    ///
    /// Returns a [`HandleError`] saying what failed.
    pub fn bind_with(
        &mut self,
        handle: Handle,
        spawn: impl FnOnce() -> Entity,
    ) -> Result<Entity, HandleError> {
        let slot = self.slot_mut(handle)?;
        ensure!(
            slot.state == SlotState::Reserved,
            WrongStateSnafu {
                slot: handle.slot,
                state: slot.state.name(),
                expected: "reserved",
            }
        );
        let entity = spawn();
        slot.state = SlotState::Bound(entity);
        Ok(entity)
    }

    /// Frees a reserved, bound or foreign slot and bumps its generation,
    /// returning the entity it named. Doesn't despawn anything.
    ///
    /// # Errors
    ///
    /// Returns a [`HandleError`] saying what failed.
    pub fn free(&mut self, handle: Handle) -> Result<Option<Entity>, HandleError> {
        let slot = self.slot_mut(handle)?;
        let entity = match slot.state {
            SlotState::Reserved => None,
            SlotState::Bound(entity) => Some(entity),
            SlotState::Foreign(entity) => {
                self.foreign.remove(&entity);
                Some(entity)
            }
            state => {
                return WrongStateSnafu {
                    slot: handle.slot,
                    state: state.name(),
                    expected: "reserved, bound or foreign",
                }
                .fail();
            }
        };
        let slot = self.slot_mut(handle)?;

        match slot.generation.checked_add(1) {
            Some(generation) => {
                slot.generation = generation;
                slot.state = SlotState::Free;
                self.free.push(handle.slot);
            }
            None => slot.state = SlotState::Retired,
        }
        self.live -= 1;

        Ok(entity)
    }

    /// State of `handle`'s slot, failing if the slot is unknown or on another
    /// generation.
    ///
    /// # Errors
    ///
    /// Returns a [`HandleError`] saying what failed.
    pub fn check(&self, handle: Handle) -> Result<SlotState, HandleError> {
        let len = self.slots.len();
        let slot = self
            .slots
            .get(handle.slot as usize)
            .context(UnknownSlotSnafu {
                slot: handle.slot,
                len,
            })?;
        ensure!(
            slot.generation == handle.generation,
            StaleGenerationSnafu {
                slot: handle.slot,
                got: handle.generation,
                current: slot.generation,
            }
        );
        Ok(slot.state)
    }

    /// The entity a bound `handle` points at. Doesn't check that the entity
    /// still exists in the world.
    ///
    /// # Errors
    ///
    /// Returns a [`HandleError`] saying what failed.
    pub fn bound(&self, handle: Handle) -> Result<Entity, HandleError> {
        let len = self.slots.len();
        let slot = self
            .slots
            .get(handle.slot as usize)
            .context(UnknownSlotSnafu {
                slot: handle.slot,
                len,
            })?;
        ensure!(
            slot.generation == handle.generation,
            StaleGenerationSnafu {
                slot: handle.slot,
                got: handle.generation,
                current: slot.generation,
            }
        );
        match slot.state {
            SlotState::Bound(entity) => Ok(entity),
            state => WrongStateSnafu {
                slot: handle.slot,
                state: state.name(),
                expected: "bound",
            }
            .fail(),
        }
    }

    /// Like [`free`](Self::free), but only for a bound slot. Returns the entity
    /// it was bound to; a reserved slot is rejected and left as is.
    ///
    /// # Errors
    ///
    /// Returns a [`HandleError`] saying what failed.
    pub fn free_bound(&mut self, handle: Handle) -> Result<Entity, HandleError> {
        let slot = self.slot_mut(handle)?;
        ensure!(
            matches!(slot.state, SlotState::Bound(_)),
            WrongStateSnafu {
                slot: handle.slot,
                state: slot.state.name(),
                expected: "bound",
            }
        );
        self.free(handle)?.context(WrongStateSnafu {
            slot: handle.slot,
            state: SlotState::Reserved.name(),
            expected: "bound",
        })
    }

    /// Sets where the guest's pool lives. `None` disables the pool.
    pub(crate) const fn set_pool_ptr(&mut self, ptr: Option<u32>) {
        self.pool_ptr = ptr;
    }

    /// Reads the guest's `count` and marks every handle it took as reserved.
    /// A count larger than what the host gave it is rejected and changes
    /// nothing.
    ///
    /// # Errors
    ///
    /// Returns a [`PoolError`] saying what failed.
    pub fn sync_pool(&mut self, memory: &[u8]) -> Result<(), PoolError> {
        let Some(ptr) = self.pool_ptr else {
            return Ok(());
        };
        let bytes = pool_bytes(memory.len(), ptr).and_then(|range| {
            memory.get(range.clone()).context(OutOfBoundsSnafu {
                start: range.start,
                end: range.end,
                memory_len: memory.len(),
            })
        })?;

        // `pool_bytes` spans the whole pool, so its count word is in range
        let count = bytes
            .get(HANDLE_POOL_COUNT_OFFSET..)
            .and_then(<[u8]>::first_chunk::<4>)
            .copied()
            .map_or(0, u32::from_le_bytes);
        ensure!(
            count as usize <= self.pool.len(),
            BadCountSnafu {
                count,
                held: self.pool.len(),
            }
        );

        let taken: Vec<Handle> = self.pool.drain(count as usize..).collect();
        for handle in taken {
            if let Ok(slot) = self.slot_mut(handle)
                && slot.state == SlotState::Pooled
            {
                slot.state = SlotState::Reserved;
            }
        }
        Ok(())
    }

    /// Reserves new slots until the pool is full or the cap is hit. Returns
    /// how many were added.
    pub fn refill_pool(&mut self) -> usize {
        if self.pool_ptr.is_none() {
            return 0;
        }
        let mut added = 0;
        while self.pool.len() < HANDLE_POOL_CAPACITY {
            match self.allocate() {
                Ok(handle) => {
                    self.pool.push(handle);
                    added += 1;
                }
                Err(_) => break,
            }
        }
        added
    }

    /// Writes the host's copy of the pool over the guest's, so guest edits to
    /// the entries are discarded.
    ///
    /// # Errors
    ///
    /// Returns a [`PoolError`] saying what failed.
    pub fn write_pool(&self, memory: &mut [u8]) -> Result<(), PoolError> {
        let Some(ptr) = self.pool_ptr else {
            return Ok(());
        };
        let memory_len = memory.len();
        let range = pool_bytes(memory_len, ptr)?;
        let bytes = memory.get_mut(range.clone()).context(OutOfBoundsSnafu {
            start: range.start,
            end: range.end,
            memory_len,
        })?;

        bytes.fill(0);
        let count = crate::abi::u32_of(self.pool.len());
        if let Some(word) = bytes
            .get_mut(HANDLE_POOL_COUNT_OFFSET..)
            .and_then(<[u8]>::first_chunk_mut::<4>)
        {
            *word = count.to_le_bytes();
        }
        for (chunk, handle) in bytes
            .get_mut(HANDLE_POOL_HANDLES_OFFSET..)
            .unwrap_or_default()
            .as_chunks_mut::<HANDLE_LEN>()
            .0
            .iter_mut()
            .zip(&self.pool)
        {
            chunk.copy_from_slice(&handle.to_le_bytes());
        }
        Ok(())
    }

    /// Syncs, refills and writes the pool, logging any failure.
    pub fn service_pool(&mut self, memory: &mut [u8]) {
        if self.pool_ptr.is_none() {
            return;
        }
        if let Err(e) = self.sync_pool(memory) {
            tracing::warn!(
                "Guest handle pool could not be read, keeping the host's copy as is: {}",
                snafu::Report::from_error(&e)
            );
        }
        self.refill_pool();
        if let Err(e) = self.write_pool(memory) {
            tracing::error!(
                "Failed to write guest handle pool, the module can't spawn until it is fixed: {}",
                snafu::Report::from_error(&e)
            );
        }
    }
}

/// Byte range of the pool at `ptr`, if it fits in memory.
fn pool_bytes(memory_len: usize, ptr: u32) -> Result<std::ops::Range<usize>, PoolError> {
    let start = ptr as usize;
    let end = start.saturating_add(HANDLE_POOL_LEN);
    ensure!(
        end <= memory_len,
        OutOfBoundsSnafu {
            start,
            end,
            memory_len,
        }
    );
    Ok(start..end)
}

/// Finds the guest's pool and fills it for the first time. A guest without
/// the export simply can't spawn.
pub(crate) fn init_pool(
    instance: &wasmtime::Instance,
    store: &mut wasmtime::Store<HostState>,
) -> Result<(), PoolInitError> {
    let Ok(func) =
        instance.get_typed_func::<(), i32>(&mut *store, endpoints::HANDLE_POOL_PTR_ENDPOINT)
    else {
        tracing::trace!(
            "guest has no `{}`, it can't spawn entities",
            endpoints::HANDLE_POOL_PTR_ENDPOINT
        );
        return Ok(());
    };
    let ptr = func
        .call(&mut *store, ())
        .context(PtrExportFailedSnafu)?
        .cast_unsigned();
    store.data_mut().handles.set_pool_ptr(Some(ptr));
    service_pool(instance, store);
    Ok(())
}

/// [`HandleTable::service_pool`] on `instance`'s memory.
pub(crate) fn service_pool(instance: &wasmtime::Instance, store: &mut wasmtime::Store<HostState>) {
    let Some(memory) = instance.get_memory(&mut *store, "memory") else {
        return;
    };
    let (data, state) = memory.data_and_store_mut(&mut *store);
    state.handles.service_pool(data);
}
