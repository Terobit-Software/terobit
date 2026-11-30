use core::fmt;

use terobit_v1_abi::handles::Handle;

use crate::ecs::{
    Commands, Spawn,
    components::{Component, ComponentId},
    handles,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Entity(Handle);

impl Entity {
    pub fn slot(&self) -> u32 {
        self.0.slot
    }

    pub fn generation(&self) -> u32 {
        self.0.generation
    }
}

#[derive(Default)]
#[must_use = "an entity is only created when `.spawn()` is called"]
pub struct EntityBuilder {
    // id, raw bytes
    components: Vec<(ComponentId, Vec<u8>)>,
}

impl EntityBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with<C: Component + bytemuck::Pod>(mut self, component: C) -> Self {
        self.components
            .push((C::ID, bytemuck::bytes_of(&component).to_vec()));
        self
    }

    pub fn spawn(self) -> Result<Entity, SpawnError> {
        let Some(handle) = handles::pop() else {
            return Err(SpawnError { builder: self });
        };
        Commands::push(Spawn::new(handle, self.components));
        Ok(Entity(handle))
    }
}

pub struct SpawnError {
    builder: EntityBuilder,
}

impl SpawnError {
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
