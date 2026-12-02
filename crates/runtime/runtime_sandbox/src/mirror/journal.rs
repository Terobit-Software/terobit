//! The structure journal: which of a module's entities may have started or
//! stopped matching a query since its mirrors last synced.
//!
//! Observers on adding and removing every component a query can name (and the
//! [`ModuleOwned`] marker itself) log the entity under its owning module, so
//! a sync only re-checks those entities instead of scanning the world. Past
//! [`MAX_MIRROR_JOURNAL`] entries a module's journal is dropped and marked
//! overflowed, and its mirrors resync in full.

use std::collections::HashMap;

use bevy::{
    camera::{Camera3d, Projection},
    ecs::{
        component::Component,
        entity::Entity,
        lifecycle::{Add, Remove},
        observer::On,
        resource::Resource,
        system::{Query, ResMut},
        world::World,
    },
    light::DirectionalLight,
    transform::components::Transform,
};
use runtime_consts::sandbox::MAX_MIRROR_JOURNAL;
use runtime_physics::{
    PhysicsBody, PhysicsCollider, PhysicsExternalForce, PhysicsExternalImpulse, PhysicsVelocity,
};

use crate::{
    owned::{ModuleId, ModuleOwned},
    render::{ModuleColor, ModuleMesh},
};

/// One module's journal.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Journal {
    /// Entities to re-check, possibly repeated, oldest first.
    pub entities: Vec<Entity>,
    /// More entities were logged than fit; resync every mirror in full.
    pub overflowed: bool,
}

impl Journal {
    fn push(&mut self, entity: Entity) {
        if self.overflowed {
            return;
        }
        if self.entities.len() >= MAX_MIRROR_JOURNAL {
            self.entities = Vec::new();
            self.overflowed = true;
            return;
        }
        self.entities.push(entity);
    }
}

/// Every module's journal since its mirrors last synced.
#[derive(Resource, Debug, Default)]
pub struct ModuleStructureLog(HashMap<ModuleId, Journal>);

impl ModuleStructureLog {
    /// Takes `module`'s journal.
    pub fn take(&mut self, module: ModuleId) -> Journal {
        self.0.remove(&module).unwrap_or_default()
    }

    /// Drops the journals of modules `keep` rejects, e.g. poisoned ones.
    pub fn retain(&mut self, mut keep: impl FnMut(ModuleId) -> bool) {
        self.0.retain(|module, _| keep(*module));
    }

    /// Logs `entity` for `module`.
    pub fn touch(&mut self, module: ModuleId, entity: Entity) {
        self.0.entry(module).or_default().push(entity);
    }
}

fn log(entity: Entity, owned: &Query<&ModuleOwned>, log: Option<ResMut<ModuleStructureLog>>) {
    let (Ok(owned), Some(mut log)) = (owned.get(entity), log) else {
        return;
    };
    log.touch(owned.module, entity);
}

#[allow(
    clippy::needless_pass_by_value,
    reason = "bevy system params are taken by value"
)]
fn on_added<C: Component>(
    event: On<Add<C>>,
    owned: Query<&ModuleOwned>,
    journal: Option<ResMut<ModuleStructureLog>>,
) {
    log(event.entity, &owned, journal);
}

#[allow(
    clippy::needless_pass_by_value,
    reason = "bevy system params are taken by value"
)]
fn on_removed<C: Component>(
    event: On<Remove<C>>,
    owned: Query<&ModuleOwned>,
    journal: Option<ResMut<ModuleStructureLog>>,
) {
    log(event.entity, &owned, journal);
}

fn observe<C: Component>(world: &mut World) {
    world.add_observer(on_added::<C>);
    world.add_observer(on_removed::<C>);
}

/// Adds the journal resource and an add and a remove observer for the marker
/// and every Bevy component a query term can need. Add new components here
/// along with `ComponentKind::is_on`.
pub fn observe_structure(world: &mut World) {
    world.init_resource::<ModuleStructureLog>();
    observe::<ModuleOwned>(world);
    observe::<Transform>(world);
    observe::<ModuleMesh>(world);
    observe::<ModuleColor>(world);
    observe::<Camera3d>(world);
    observe::<Projection>(world);
    observe::<DirectionalLight>(world);
    observe::<PhysicsBody>(world);
    observe::<PhysicsCollider>(world);
    observe::<PhysicsVelocity>(world);
    observe::<PhysicsExternalForce>(world);
    observe::<PhysicsExternalImpulse>(world);
}
