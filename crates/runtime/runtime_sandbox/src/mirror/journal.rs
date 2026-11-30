//! The structure journal: which of a script's entities may have started or
//! stopped matching a query since its mirrors last synced.
//!
//! Observers on adding and removing every component a query can name (and the
//! [`ScriptOwned`] marker itself) log the entity under its owning script, so
//! a sync only re-checks those entities instead of scanning the world. Past
//! [`MAX_MIRROR_JOURNAL`] entries a script's journal is dropped and marked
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

use crate::{
    owned::{ScriptId, ScriptOwned},
    render::{ScriptColor, ScriptMesh},
};

/// One script's journal.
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

/// Every script's journal since its mirrors last synced.
#[derive(Resource, Debug, Default)]
pub struct ScriptStructureLog(HashMap<ScriptId, Journal>);

impl ScriptStructureLog {
    /// Takes `script`'s journal.
    pub fn take(&mut self, script: ScriptId) -> Journal {
        self.0.remove(&script).unwrap_or_default()
    }

    /// Drops the journals of scripts `keep` rejects, e.g. poisoned ones.
    pub fn retain(&mut self, mut keep: impl FnMut(ScriptId) -> bool) {
        self.0.retain(|script, _| keep(*script));
    }

    /// Logs `entity` for `script`.
    pub fn touch(&mut self, script: ScriptId, entity: Entity) {
        self.0.entry(script).or_default().push(entity);
    }
}

fn log(entity: Entity, owned: &Query<&ScriptOwned>, log: Option<ResMut<ScriptStructureLog>>) {
    let (Ok(owned), Some(mut log)) = (owned.get(entity), log) else {
        return;
    };
    log.touch(owned.script, entity);
}

fn on_added<C: Component>(
    event: On<Add<C>>,
    owned: Query<&ScriptOwned>,
    journal: Option<ResMut<ScriptStructureLog>>,
) {
    log(event.entity, &owned, journal);
}

fn on_removed<C: Component>(
    event: On<Remove<C>>,
    owned: Query<&ScriptOwned>,
    journal: Option<ResMut<ScriptStructureLog>>,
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
    world.init_resource::<ScriptStructureLog>();
    observe::<ScriptOwned>(world);
    observe::<Transform>(world);
    observe::<ScriptMesh>(world);
    observe::<ScriptColor>(world);
    observe::<Camera3d>(world);
    observe::<Projection>(world);
    observe::<DirectionalLight>(world);
}
