use core::fmt;

use terobit_v1_abi::handles::Handle;

use crate::ecs::{
    Commands, Spawn,
    components::{Component, ComponentId},
    handles,
};

/// A handle to an entity this script spawned, returned by
/// [`EntityBuilder::spawn`].
///
/// Only valid inside this script. Once the entity is gone the handle goes
/// stale and never refers to a different entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Entity(Handle);

impl Entity {
    /// The slot in this script's handle table.
    pub fn slot(&self) -> u32 {
        self.0.slot
    }

    /// How many times the slot has been reused.
    pub fn generation(&self) -> u32 {
        self.0.generation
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
    /// exists. Fails if the handle pool is empty; [`Commands::flush`] refills
    /// it, as does the start of the next stage.
    pub fn spawn(self) -> Result<Entity, SpawnError> {
        let Some(handle) = handles::pop() else {
            return Err(SpawnError { builder: self });
        };
        Commands::push(Spawn::new(handle, self.components));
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
}
