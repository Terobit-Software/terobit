//! Setup helpers for benches, which can only use the public API.

use bevy::ecs::{bundle::Bundle, entity::Entity, world::World};

use crate::{HostState, owned::ScriptOwned};

/// A world set up like the plugin's: despawn log, despawn observer and the
/// structure journal.
pub fn world() -> World {
    let mut world = World::new();
    world.init_resource::<crate::owned::ScriptDespawnLog>();
    world.add_observer(crate::owned::on_script_owned_removed);
    crate::mirror::journal::observe_structure(&mut world);
    world
}

/// Spawns `n` entities owned by `state`'s script, each with `make(i)`,
/// binding a handle to each without going through commands.
pub fn spawn_owned<B: Bundle>(
    world: &mut World,
    state: &mut HostState,
    n: usize,
    mut make: impl FnMut(usize) -> B,
) -> Vec<Entity> {
    let script = state.id;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let bundle = make(i);
        let bound = state
            .handles
            .bind_fresh(|handle| world.spawn((ScriptOwned { script, handle }, bundle)).id());
        match bound {
            Ok(handle) => {
                if let Some(entity) = state.handles.resolve(handle, world) {
                    out.push(entity);
                }
            }
            Err(e) => panic!("bench setup ran out of handles at {i}: {e}"),
        }
    }
    out
}
