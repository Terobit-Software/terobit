//! Setup helpers for benches, which can only use the public API.

use bevy::ecs::{bundle::Bundle, entity::Entity, world::World};

use crate::{HostState, owned::ModuleOwned};

/// A world set up like the plugin's: despawn log, despawn observer and the
/// structure journal.
pub fn world() -> World {
    let mut world = World::new();
    world.init_resource::<crate::owned::ModuleDespawnLog>();
    world.add_observer(crate::owned::on_module_owned_removed);
    world.add_observer(crate::owned::on_foreign_held_removed);
    world.init_resource::<crate::contacts::ContactRouting>();
    world.add_observer(crate::contacts::on_owned_collider_removed);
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

/// A guest built from `wat`, linked with the log, flush, DIRECT, MIRROR and
/// physics host calls, in a store holding `state`.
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
    crate::host::physics::link(&mut linker)?;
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

/// Loads `bytes` (wasm, or WAT text) as a module named `name`, the way a
/// pack's module is loaded. Needs the plugin and a `Time` resource.
pub fn load_module(world: &mut World, name: &str, bytes: &[u8]) {
    crate::loader::load_module(world, name, bytes);
}

/// A copy of loaded module `index`'s whole memory, poisoned or not.
pub fn module_memory(world: &mut World, index: usize) -> Vec<u8> {
    let mut sandbox = world.resource_mut::<crate::RuntimeSandboxResource>();
    let Some(module) = sandbox.instances.get_mut(index) else {
        return Vec::new();
    };
    match module.instance.get_memory(&mut module.store, "memory") {
        Some(memory) => memory.data(&module.store).to_vec(),
        None => Vec::new(),
    }
}

/// Writes `bytes` at `at` in loaded module `index`'s memory. Returns false if
/// it doesn't fit.
pub fn write_module_memory(world: &mut World, index: usize, at: usize, bytes: &[u8]) -> bool {
    let mut sandbox = world.resource_mut::<crate::RuntimeSandboxResource>();
    let Some(module) = sandbox.instances.get_mut(index) else {
        return false;
    };
    let Some(memory) = module.instance.get_memory(&mut module.store, "memory") else {
        return false;
    };
    memory.write(&mut module.store, at, bytes).is_ok()
}

/// Whether loaded module `index` was poisoned.
pub fn is_poisoned(world: &World, index: usize) -> Option<bool> {
    world
        .resource::<crate::RuntimeSandboxResource>()
        .instances
        .get(index)
        .map(|module| module.poisoned)
}

/// Runs `f` with loaded module `index`'s host state and the world, e.g. to
/// bind entities with [`spawn_owned`].
pub fn with_module_state<R>(
    world: &mut World,
    index: usize,
    f: impl FnOnce(&mut World, &mut HostState) -> R,
) -> Option<R> {
    world.resource_scope(
        |world, mut sandbox: bevy::ecs::world::Mut<crate::RuntimeSandboxResource>| {
            let module = sandbox.instances.get_mut(index)?;
            Some(f(world, module.store.data_mut()))
        },
    )
}

/// A guest that logs every stage call, for tests and benches. Its memory:
pub mod probe {
    use terobit_v1_abi::{endpoints, frame_info::FrameInfo};

    /// where the host writes the frame info
    pub const FRAME_INFO_AT: usize = 0;
    /// `u32` call counters for pre-physics, post-physics, pre-render and
    /// post-render
    pub const CALLS_AT: [usize; 4] = [64, 68, 72, 76];
    /// `u32` records logged, past `LOG_CAPACITY` only counted
    pub const LOG_LEN_AT: usize = 80;
    /// a nonzero `u32` here makes the next pre-physics trap
    pub const TRAP_PRE_AT: usize = 84;
    /// a nonzero `u32` here makes the next pre-physics submit that many bytes
    /// from `COMMANDS_AT` as its command buffer, once
    pub const SUBMIT_AT: usize = 88;
    /// the despawn notice buffer
    pub const NOTICES_AT: usize = 2048;
    pub const POOL_AT: usize = 4096;
    pub const STATUS_AT: usize = 7000;
    /// the command buffer
    pub const COMMANDS_AT: usize = 8192;
    /// the log: one 64 byte record per call, see [`Record`]
    pub const LOG_AT: usize = 16384;
    pub const RECORD_LEN: usize = 64;
    pub const LOG_CAPACITY: usize = 2048;

    /// stage ids in [`Record::stage`]
    pub const PRE_PHYSICS: u32 = 1;
    pub const POST_PHYSICS: u32 = 2;
    pub const PRE_RENDER: u32 = 3;
    pub const POST_RENDER: u32 = 4;

    /// one stage call as the guest saw it
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct Record {
        pub stage: u32,
        /// the despawn notice count written before this call
        pub notices: u32,
        /// the frame info written before this call
        pub info: FrameInfo,
    }

    /// the guest. each physics stage also runs a loop of `work` iterations
    #[must_use]
    pub fn wat(work: u32) -> String {
        let pages = (LOG_AT + LOG_CAPACITY * RECORD_LEN).div_ceil(65536);
        let [pre, post, pre_render, post_render] = CALLS_AT;
        format!(
            r#"(module
  (memory (export "memory") {pages})
  (global $cmd_len (mut i32) (i32.const 0))
  (global $sink (mut i32) (i32.const 0))
  (func (export "{frame_info}") (result i32) (i32.const {FRAME_INFO_AT}))
  (func (export "{notices}") (result i32) (i32.const {NOTICES_AT}))
  (func (export "{pool}") (result i32) (i32.const {POOL_AT}))
  (func (export "{status}") (result i32) (i32.const {STATUS_AT}))
  (func (export "{commands}") (result i32) (i32.const {COMMANDS_AT}))
  (func (export "{commands_len}") (result i32) (global.get $cmd_len))
  (func (export "{commands_clear}") (global.set $cmd_len (i32.const 0)))
  (func (export "{main}"))

  (func $work (local $i i32)
    (block $done (loop $next
      (br_if $done (i32.ge_u (local.get $i) (i32.const {work})))
      (global.set $sink (i32.add (i32.mul (global.get $sink) (i32.const 31)) (local.get $i)))
      (local.set $i (i32.add (local.get $i) (i32.const 1)))
      (br $next))))

  (func $record (param $stage i32) (param $counter i32)
    (local $n i32) (local $at i32)
    (i32.store (local.get $counter) (i32.add (i32.load (local.get $counter)) (i32.const 1)))
    (local.set $n (i32.load (i32.const {LOG_LEN_AT})))
    (if (i32.lt_u (local.get $n) (i32.const {LOG_CAPACITY})) (then
      (local.set $at (i32.add (i32.const {LOG_AT}) (i32.mul (local.get $n) (i32.const {RECORD_LEN}))))
      (i32.store (local.get $at) (local.get $stage))
      (i32.store (i32.add (local.get $at) (i32.const 4)) (i32.load (i32.const {NOTICES_AT})))
      (memory.copy (i32.add (local.get $at) (i32.const 8)) (i32.const {FRAME_INFO_AT}) (i32.const 48))))
    (i32.store (i32.const {LOG_LEN_AT}) (i32.add (local.get $n) (i32.const 1))))

  (func (export "{pre_physics}")
    (if (i32.load (i32.const {TRAP_PRE_AT})) (then unreachable))
    (call $record (i32.const {PRE_PHYSICS}) (i32.const {pre}))
    (if (i32.load (i32.const {SUBMIT_AT})) (then
      (global.set $cmd_len (i32.load (i32.const {SUBMIT_AT})))
      (i32.store (i32.const {SUBMIT_AT}) (i32.const 0))))
    (call $work))
  (func (export "{post_physics}")
    (call $record (i32.const {POST_PHYSICS}) (i32.const {post}))
    (call $work))
  (func (export "{pre_render_name}")
    (call $record (i32.const {PRE_RENDER}) (i32.const {pre_render})))
  (func (export "{post_render_name}")
    (call $record (i32.const {POST_RENDER}) (i32.const {post_render})))
)"#,
            frame_info = endpoints::FRAME_INFO_PTR_ENDPOINT,
            notices = endpoints::DESPAWN_NOTICES_PTR_ENDPOINT,
            pool = endpoints::HANDLE_POOL_PTR_ENDPOINT,
            status = endpoints::COMMAND_STATUS_PTR_ENDPOINT,
            commands = endpoints::COMMANDS_PTR_ENDPOINT,
            commands_len = endpoints::COMMANDS_LEN_ENDPOINT,
            commands_clear = endpoints::COMMANDS_CLEAR_ENDPOINT,
            main = endpoints::MAIN_ENTRYPOINT,
            pre_physics = endpoints::PRE_PHYSICS_ENTRYPOINT,
            post_physics = endpoints::POST_PHYSICS_ENTRYPOINT,
            pre_render_name = endpoints::PRE_RENDER_ENTRYPOINT,
            post_render_name = endpoints::POST_RENDER_ENTRYPOINT,
        )
    }

    fn u32_at(memory: &[u8], at: usize) -> u32 {
        memory
            .get(at..at + 4)
            .and_then(|b| b.try_into().ok())
            .map_or_default(u32::from_le_bytes)
    }

    /// calls so far of pre-physics, post-physics, pre-render, post-render
    #[must_use]
    pub fn calls(memory: &[u8]) -> [u32; 4] {
        CALLS_AT.map(|at| u32_at(memory, at))
    }

    /// every logged call, oldest first
    #[must_use]
    pub fn records(memory: &[u8]) -> Vec<Record> {
        let n = (u32_at(memory, LOG_LEN_AT) as usize).min(LOG_CAPACITY);
        (0..n)
            .filter_map(|i| {
                let at = LOG_AT + i * RECORD_LEN;
                let info = memory.get(at + 8..at + 8 + 48)?;
                Some(Record {
                    stage: u32_at(memory, at),
                    notices: u32_at(memory, at + 4),
                    info: bytemuck::pod_read_unaligned(info),
                })
            })
            .collect()
    }
}
