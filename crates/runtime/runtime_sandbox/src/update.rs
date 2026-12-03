use bevy::ecs::world::{Mut, World};
use runtime_consts::sandbox::WASM_CYCLE_TICKS;
use terobit_v1_abi::endpoints;

use crate::RuntimeSandboxResource;

/// which update stage a call is
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    PrePhysics,
    PostPhysics,
    PreRender,
    PostRender,
}

impl Stage {
    const fn entrypoint(self) -> &'static str {
        match self {
            Self::PrePhysics => endpoints::PRE_PHYSICS_ENTRYPOINT,
            Self::PostPhysics => endpoints::POST_PHYSICS_ENTRYPOINT,
            Self::PreRender => endpoints::PRE_RENDER_ENTRYPOINT,
            Self::PostRender => endpoints::POST_RENDER_ENTRYPOINT,
        }
    }
}

/// calls `stage` on every instance that exports it, each call under a fresh
/// epoch deadline so it gets the full `WASM_CYCLE_BUDGET` however many times a
/// frame the stage runs. an instance that traps is poisoned and skipped from
/// then on, later ticks of the same frame included.
fn call_entrypoint(world: &mut World, stage: Stage) {
    let name = stage.entrypoint();
    world.resource_scope(|_, mut sandbox: Mut<RuntimeSandboxResource>| {
        for module in sandbox.instances.iter_mut().filter(|s| !s.poisoned) {
            let instance = module.instance;
            let store = &mut module.store;
            store.set_epoch_deadline(WASM_CYCLE_TICKS);

            let Ok(func) = instance.get_typed_func::<(), ()>(&mut *store, name) else {
                continue;
            };
            if let Err(e) = func.call(store, ()) {
                tracing::error!("`{}` failed: {:?}", name, e);
                module.poison(&format!("`{name}` trapped"));
            }
        }
    });
}

/// the pre-physics stage, once per tick in `FixedUpdate`
pub fn pre_physics_update(world: &mut World) {
    call_entrypoint(world, Stage::PrePhysics);
}

/// the post-physics stage, once per tick in `FixedUpdate`
pub fn post_physics_update(world: &mut World) {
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
