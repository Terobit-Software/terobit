use core::fmt;

use terobit_v1_abi::handles::Handle;

use crate::{
    ecs::{
        components::{Component, ComponentId, Components},
        handles, Commands, Despawn, Insert, Remove, Spawn,
    },
    physics::HandleError,
};

/// A handle to an entity this module spawned, returned by
/// [`EntityBuilder::spawn`].
///
/// Only valid inside this module. Once the entity is gone the handle goes
/// stale and never refers to a different entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct Entity(Handle);

impl Entity {
    pub(crate) const fn from_handle(handle: Handle) -> Self {
        Self(handle)
    }

    pub(crate) const fn handle(self) -> Handle {
        self.0
    }

    /// The slot in this module's handle table.
    #[must_use]
    pub const fn slot(&self) -> u32 {
        self.0.slot
    }

    /// How many times the slot has been reused.
    #[must_use]
    pub const fn generation(&self) -> u32 {
        self.0.generation
    }

    /// Queues a despawn of this entity. The host removes it when it next reads
    /// commands, and the handle goes stale.
    ///
    /// Takes the entity by value, but it is `Copy`: despawning a copy again is
    /// rejected by the host and logged, nothing else happens.
    pub fn despawn(self) {
        Commands::push(&Despawn::new(self.0));
    }

    /// Queues an insert of `component`, replacing it if the entity already has
    /// one. The host applies it when it next reads commands.
    pub fn insert<C: Component + bytemuck::Pod>(self, component: C) {
        Commands::push(&Insert::new(
            self.0,
            vec![(C::ID, bytemuck::bytes_of(&component).to_vec())],
        ));
    }

    /// Reads this entity's `C` now, from the host: `Ok(None)` if it doesn't
    /// have one. Each call is a host call; for many entities use a
    /// [`Query`](crate::ecs::Query) or [`Mirror`](crate::ecs::Mirror).
    ///
    /// # Errors
    ///
    /// Returns a [`HandleError`] saying what failed.
    pub fn get<C: Component + bytemuck::Pod>(&self) -> Result<Option<C>, HandleError> {
        crate::physics::handle_get(self.0)
    }

    /// Queues a removal of `C`, one component or a tuple of them, e.g.
    /// `entity.remove::<Transform>()`. Components the entity doesn't have are
    /// ignored.
    pub fn remove<C: Components>(self) {
        Commands::push(&Remove::new(self.0, C::IDS));
    }
}

/// Builds an entity. Call [`spawn`](Self::spawn) to queue it.
#[derive(Default)]
#[must_use = "an entity is only created when `.spawn()` is called"]
pub struct EntityBuilder {
    // id, raw bytes
    components: Vec<(ComponentId, Vec<u8>)>,
}

impl EntityBuilder {
    /// An entity with no components.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds `component` to the entity.
    pub fn with<C: Component + bytemuck::Pod>(mut self, component: C) -> Self {
        self.components
            .push((C::ID, bytemuck::bytes_of(&component).to_vec()));
        self
    }

    /// Queues the spawn. The host creates the entity when it next reads
    /// commands.
    ///
    /// The handle is returned right away and can be used before the entity
    /// exists. If the host rejects the buffer it's in, nothing is spawned and
    /// the handle is already stale (see [`Commands::last_status`]). Fails if
    /// the handle pool is empty; [`Commands::flush`] refills
    /// it, as does the start of the next stage.
    ///
    /// # Errors
    ///
    /// Returns a [`SpawnError`] saying what failed.
    pub fn spawn(self) -> Result<Entity, SpawnError> {
        let Some(handle) = handles::pop() else {
            return Err(SpawnError { builder: self });
        };
        Commands::push(&Spawn::new(handle, self.components));
        Ok(Entity(handle))
    }
}

/// [`EntityBuilder::spawn`] failed because no handles were left. Holds the
/// builder so the spawn can be retried.
pub struct SpawnError {
    builder: EntityBuilder,
}

impl SpawnError {
    /// Gets the builder back to retry the spawn.
    pub fn into_builder(self) -> EntityBuilder {
        self.builder
    }
}

impl fmt::Debug for SpawnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SpawnError")
            .field("components", &self.builder.components.len())
            .finish()
    }
}

impl fmt::Display for SpawnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the handle pool is empty, call `Commands::flush` or wait for the next stage")
    }
}

impl core::error::Error for SpawnError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ecs::components::Transform;

    #[test]
    fn spawn_pops_handles_in_order_then_fails() {
        let a = Handle {
            slot: 0,
            generation: 0,
        };
        let b = Handle {
            slot: 1,
            generation: 3,
        };
        handles::fill(&[a, b]);

        let first = EntityBuilder::new().with(Transform::IDENTITY).spawn();
        let second = EntityBuilder::new().spawn();
        let third = EntityBuilder::new().with(Transform::IDENTITY).spawn();

        assert_eq!(first.ok(), Some(Entity(b)));
        assert_eq!(second.ok(), Some(Entity(a)));
        let err = match third {
            Ok(e) => panic!("spawn with an empty pool returned {e:?}"),
            Err(e) => e,
        };
        assert_eq!(err.into_builder().components.len(), 1);
    }

    #[test]
    fn despawn_payload_is_exactly_the_handle() {
        use crate::ecs::Command;

        let handle = Handle {
            slot: 7,
            generation: 2,
        };
        let mut payload = Vec::new();
        Despawn::new(handle).encode(&mut payload);
        assert_eq!(payload, handle.to_le_bytes());
        assert_eq!(
            <Despawn as Command>::OPCODE,
            terobit_v1_abi::commands::DESPAWN
        );
    }

    #[test]
    fn insert_and_remove_payloads() {
        use crate::ecs::Command;

        let handle = Handle {
            slot: 3,
            generation: 1,
        };

        let mut payload = Vec::new();
        Insert::new(handle, vec![(Transform::ID, vec![9, 8, 7])]).encode(&mut payload);
        let mut expected = handle.to_le_bytes().to_vec();
        expected.extend_from_slice(&Transform::ID.to_le_bytes());
        expected.extend_from_slice(&3u32.to_le_bytes());
        expected.extend_from_slice(&[9, 8, 7]);
        assert_eq!(payload, expected);

        let mut payload = Vec::new();
        Remove::new(handle, <Transform as Components>::IDS).encode(&mut payload);
        let mut expected = handle.to_le_bytes().to_vec();
        expected.extend_from_slice(&Transform::ID.to_le_bytes());
        assert_eq!(payload, expected);
    }
}
