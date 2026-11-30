use bevy::ecs::world::{Mut, World};
use runtime_consts::sandbox::WASM_CYCLE_TICKS;
use terobit_v1_abi::endpoints;

use crate::{
    HostState, RuntimeSandboxResource,
    commands::read_and_apply_commands,
    handles::service_pool,
    host::{mirror, state::with_world},
    mirror::journal::ScriptStructureLog,
    owned::{ScriptDespawnLog, ScriptId, drain_despawns, write_notices},
};

/// Frees slots of entities removed since the last look, then writes the next
/// batch of despawn notices into the guest. A guest without the export can't
/// read them, so its queue is dropped.
pub(crate) fn deliver_notices(
    instance: &wasmtime::Instance,
    store: &mut wasmtime::Store<HostState>,
    world: &mut World,
) {
    {
        let HostState {
            id,
            handles,
            notices,
            ..
        } = store.data_mut();
        drain_despawns(world, *id, handles, notices);
    }

    let ptr = match instance
        .get_typed_func::<(), i32>(&mut *store, endpoints::DESPAWN_NOTICES_PTR_ENDPOINT)
    {
        Ok(func) => match func.call(&mut *store, ()) {
            Ok(ptr) => ptr as u32,
            Err(e) => {
                tracing::error!(
                    "guest despawn notices export `{}` failed, keeping its notices queued: {:?}",
                    endpoints::DESPAWN_NOTICES_PTR_ENDPOINT,
                    e
                );
                return;
            }
        },
        Err(_) => {
            store.data_mut().notices = Default::default();
            return;
        }
    };
    let Some(memory) = instance.get_memory(&mut *store, "memory") else {
        return;
    };
    let (data, state) = memory.data_and_store_mut(&mut *store);
    let batch = state.notices.take_batch();
    if let Err(e) = write_notices(data, ptr, &batch) {
        state.notices.restore(&batch);
        tracing::warn!(
            "Failed to write the guest's despawn notices, keeping them queued: {}",
            snafu::Report::from_error(&e)
        );
    }
}

/// calls `name` on every instance that exports it, under a fresh epoch deadline
/// so every cycle (pre-physics, post-physics, pre-render, post-render) gets a
/// full time budget. each instance's command buffer is read and applied at the
/// end of its cycle. an instance that traps is poisoned: its commands from that
/// cycle are dropped and it is skipped from then on
fn call_entrypoint(world: &mut World, name: &str) {
    world.resource_scope(|world, mut sandbox: Mut<RuntimeSandboxResource>| {
        // a poisoned script never reads its log, so drop it
        let live = |id: ScriptId| {
            sandbox
                .instances
                .iter()
                .any(|s| !s.poisoned && s.store.data().id() == id)
        };
        if let Some(mut log) = world.get_resource_mut::<ScriptDespawnLog>() {
            log.retain(live);
        }
        if let Some(mut log) = world.get_resource_mut::<ScriptStructureLog>() {
            log.retain(live);
        }
        for script in sandbox.instances.iter_mut().filter(|s| !s.poisoned) {
            let instance = script.instance;
            let store = &mut script.store;
            store.set_epoch_deadline(WASM_CYCLE_TICKS);

            let Ok(func) = instance.get_typed_func::<(), ()>(&mut *store, name) else {
                continue;
            };
            deliver_notices(&instance, store, world);
            service_pool(&instance, store);
            if let Err(e) = mirror::sync_instance(&instance, store, world) {
                tracing::error!(
                    "Mirror sync before `{}` failed: {}",
                    name,
                    snafu::Report::from_error(&e)
                );
                script.poison(&format!("mirror reserve trapped before `{}`", name));
                continue;
            }
            if let Err(e) = with_world(store, world, |store| func.call(store, ())) {
                tracing::error!("`{}` failed: {:?}", name, e);
                script.poison(&format!("`{}` trapped", name));
                continue;
            }
            // the guest's mirror edits land before its commands do
            mirror::writeback_instance(&instance, store, world);
            if let Err(e) = read_and_apply_commands(&instance, store, world) {
                tracing::error!("`{}` failed: {:?}", name, e);
                script.poison(&format!("`{}` trapped", name));
                continue;
            };
        }
    });
}

pub fn pre_physics_update(world: &mut World) {
    call_entrypoint(world, endpoints::PRE_PHYSICS_ENTRYPOINT);
}

pub fn post_physics_update(world: &mut World) {
    call_entrypoint(world, endpoints::POST_PHYSICS_ENTRYPOINT);
}

pub fn pre_render_update(world: &mut World) {
    call_entrypoint(world, endpoints::PRE_RENDER_ENTRYPOINT);
}

pub fn post_render_update(world: &mut World) {
    call_entrypoint(world, endpoints::POST_RENDER_ENTRYPOINT);
}
