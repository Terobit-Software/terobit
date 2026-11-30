//! Setup helpers for benches, which can only use the public API.

use bevy::ecs::{bundle::Bundle, entity::Entity, world::World};

use crate::{HostState, owned::ModuleOwned};

/// A world set up like the plugin's: despawn log, despawn observer and the
/// structure journal.
pub fn world() -> World {
    let mut world = World::new();
    world.init_resource::<crate::owned::ModuleDespawnLog>();
    world.add_observer(crate::owned::on_module_owned_removed);
    crate::mirror::journal::observe_structure(&mut world);
    world
}

/// Spawns `n` entities owned by `state`'s module, each with `make(i)`,
/// binding a handle to each without going through commands.
pub fn spawn_owned<B: Bundle>(
    world: &mut World,
    state: &mut HostState,
    n: usize,
    mut make: impl FnMut(usize) -> B,
) -> Vec<Entity> {
    let module = state.id;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let bundle = make(i);
        let bound = state
            .handles
            .bind_fresh(|handle| world.spawn((ModuleOwned { module, handle }, bundle)).id());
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

/// A guest built from `wat`, linked with the log, flush, DIRECT and MIRROR
/// host calls, in a store holding `state`.
pub fn wasm_guest(
    wat: &str,
    state: HostState,
) -> wasmtime::Result<(wasmtime::Store<HostState>, wasmtime::Instance)> {
    let engine = wasmtime::Engine::default();
    let mut linker = wasmtime::Linker::new(&engine);
    crate::host::log::link(&mut linker)?;
    crate::host::flush::link(&mut linker)?;
    crate::host::query::link(&mut linker)?;
    crate::host::mirror::link(&mut linker)?;
    let module = wasmtime::Module::new(&engine, wat)?;
    let mut store = wasmtime::Store::new(&engine, state);
    let instance = linker.instantiate(&mut store, &module)?;
    Ok((store, instance))
}

/// Calls the guest's `name(a, b)` with `world` reachable, as a stage does.
pub fn call(
    store: &mut wasmtime::Store<HostState>,
    instance: &wasmtime::Instance,
    world: &mut World,
    name: &str,
    args: (i32, i32),
) -> wasmtime::Result<i32> {
    let func = instance.get_typed_func::<(i32, i32), i32>(&mut *store, name)?;
    crate::host::state::with_world(store, world, |store| func.call(store, args))
}
