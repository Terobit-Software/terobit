use bevy::ecs::world::{Mut, World};
use bevy::time::{Fixed, Time};
use runtime_consts::sandbox::WASM_CYCLE_TICKS;
use terobit_v1_abi::endpoints;

use crate::{
    HostState, RuntimeSandboxResource,
    commands::read_and_apply_commands,
    contacts::{route_contacts, write_contact_notices},
    frame_info::write_cached,
    handles::service_pool,
    host::{mirror, state::with_world},
    mirror::journal::ModuleStructureLog,
    owned::{ModuleDespawnLog, ModuleId, drain_despawns, write_notices},
};

/// Writes the next batch of despawn notices, then of contact notices, into
/// the guest.
pub(crate) fn deliver_notices(
    instance: &wasmtime::Instance,
    store: &mut wasmtime::Store<HostState>,
    world: &mut World,
) {
    deliver_despawn_notices(instance, store, world);
    write_contact_notices(instance, store);
}

/// Frees slots of entities removed since the last look, then writes the next
/// batch of despawn notices into the guest. A guest without the export can't
/// read them, so its queue is dropped.
fn deliver_despawn_notices(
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

/// which update stage a call is
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    PrePhysics,
    PostPhysics,
    PreRender,
    PostRender,
}

impl Stage {
    fn entrypoint(self) -> &'static str {
        match self {
            Stage::PrePhysics => endpoints::PRE_PHYSICS_ENTRYPOINT,
            Stage::PostPhysics => endpoints::POST_PHYSICS_ENTRYPOINT,
            Stage::PreRender => endpoints::PRE_RENDER_ENTRYPOINT,
            Stage::PostRender => endpoints::POST_RENDER_ENTRYPOINT,
        }
    }
}

/// calls `stage` on every instance that exports it, each call under a fresh
/// epoch deadline so it gets the full `WASM_CYCLE_BUDGET` however many times a
/// frame the stage runs. each instance's command buffer is read and applied at
/// the end of its call. an instance that traps is poisoned: its commands from
/// that call are dropped and it is skipped from then on, later ticks of the
/// same frame included.
///
/// the physics stages run once per tick: pre-physics starts a module's next
/// tick, and both write the tick fields of its frame info first. a module
/// without the stage's export still counts the tick
fn call_entrypoint(world: &mut World, stage: Stage) {
    let name = stage.entrypoint();
    let fixed_delta_secs = world
        .get_resource::<Time<Fixed>>()
        .map(|fixed| fixed.timestep().as_secs_f64());
    world.resource_scope(|world, mut sandbox: Mut<RuntimeSandboxResource>| {
        // a poisoned module never reads its log, so drop it
        let live = |id: ModuleId| {
            sandbox
                .instances
                .iter()
                .any(|s| !s.poisoned && s.store.data().id() == id)
        };
        if let Some(mut log) = world.get_resource_mut::<ModuleDespawnLog>() {
            log.retain(live);
        }
        if let Some(mut log) = world.get_resource_mut::<ModuleStructureLog>() {
            log.retain(live);
        }
        for module in sandbox.instances.iter_mut().filter(|s| !s.poisoned) {
            if matches!(stage, Stage::PrePhysics | Stage::PostPhysics) {
                if stage == Stage::PrePhysics {
                    module.tick = module.tick.wrapping_add(1);
                }
                module.frame_info.tick = module.tick;
                if let Some(secs) = fixed_delta_secs {
                    module.frame_info.fixed_delta_secs = secs;
                }
                write_cached(module);
            }
            let instance = module.instance;
            let store = &mut module.store;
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
                module.poison(&format!("mirror reserve trapped before `{}`", name));
                continue;
            }
            if let Err(e) = with_world(store, world, |store| func.call(store, ())) {
                tracing::error!("`{}` failed: {:?}", name, e);
                module.poison(&format!("`{}` trapped", name));
                continue;
            }
            // the guest's mirror edits land before its commands do
            mirror::writeback_instance(&instance, store, world);
            if let Err(e) = read_and_apply_commands(&instance, store, world) {
                tracing::error!("`{}` failed: {:?}", name, e);
                module.poison(&format!("`{}` trapped", name));
                continue;
            };
        }
    });
}

/// the pre-physics stage, once per tick in `FixedUpdate`
pub fn pre_physics_update(world: &mut World) {
    call_entrypoint(world, Stage::PrePhysics);
}

/// the post-physics stage, once per tick in `FixedUpdate`. the physics
/// watchdog looks at the step first, then the tick's contact events are
/// queued for their modules, so they arrive in this stage
pub fn post_physics_update(world: &mut World) {
    crate::physics_guard::watch(world);
    route_contacts(world);
    call_entrypoint(world, Stage::PostPhysics);
}

/// the pre-render stage, once per frame in `Update`
pub fn pre_render_update(world: &mut World) {
    call_entrypoint(world, Stage::PreRender);
}

/// the post-render stage, once per frame in `First`, for the frame before
pub fn post_render_update(world: &mut World) {
    call_entrypoint(world, Stage::PostRender);
}
