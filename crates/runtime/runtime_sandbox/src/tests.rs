use bevy::{
    asset::Assets,
    camera::{Camera3d, Projection},
    ecs::{entity::Entity, world::World},
    light::DirectionalLight,
    math::Vec3,
    mesh::{Mesh, Mesh3d},
    pbr::{MeshMaterial3d, StandardMaterial},
    transform::components::Transform,
};
use terobit_v1_abi::{
    commands::{DESPAWN, INSERT, REMOVE, SPAWN},
    ecs::components::{
        camera::{self, CAMERA_COMPONENT_ID},
        color::{self, COLOR_COMPONENT_ID},
        light::{self, DIRECTIONAL_LIGHT_COMPONENT_ID},
        mesh::{self, MESH_COMPONENT_ID, MESH_SHAPE_CUBOID, MESH_SHAPE_PLANE, MESH_SHAPE_SPHERE},
        transform::{self, TRANSFORM_COMPONENT_ID},
    },
    handles::{HANDLE_POOL_CAPACITY, HANDLE_POOL_LEN, Handle},
};

use crate::{
    HostState,
    commands::{GuestCommand, parse_commands, read_and_apply_commands, sync_and_apply},
    handles::{HandleTable, SlotState, init_pool},
    host::{flush, state::with_world},
    render::{MeshShape, ScriptColor, ScriptMesh, ScriptRenderCache, apply_script_render},
};

const POOL_PTR: u32 = 0;

fn memory() -> Vec<u8> {
    vec![0; HANDLE_POOL_LEN]
}

fn take_top(memory: &mut [u8]) -> Handle {
    let count = u32::from_le_bytes([memory[0], memory[1], memory[2], memory[3]]) - 1;
    memory[0..4].copy_from_slice(&count.to_le_bytes());
    let at = 4 + count as usize * 8;
    let mut bytes = [0; 8];
    bytes.copy_from_slice(&memory[at..at + 8]);
    Handle::from_le_bytes(bytes)
}

fn spawn_record(handle: Handle, components: &[u8]) -> GuestCommand {
    let mut payload = handle.to_le_bytes().to_vec();
    payload.extend_from_slice(components);
    GuestCommand {
        opcode: SPAWN,
        payload,
    }
}

fn despawn_record(handle: Handle) -> GuestCommand {
    GuestCommand {
        opcode: DESPAWN,
        payload: handle.to_le_bytes().to_vec(),
    }
}

/// Takes a handle and spawns it, returning the handle and its entity.
fn spawned(world: &mut World, table: &mut HandleTable, memory: &mut [u8]) -> (Handle, Entity) {
    let handle = take_top(memory);
    sync_and_apply(world, memory, table, &[spawn_record(handle, &[])]);
    match table.resolve(handle, world) {
        Some(entity) => (handle, entity),
        None => panic!("spawned handle {handle:?} did not resolve"),
    }
}

fn insert_record(handle: Handle, components: &[u8]) -> GuestCommand {
    let mut payload = handle.to_le_bytes().to_vec();
    payload.extend_from_slice(components);
    GuestCommand {
        opcode: INSERT,
        payload,
    }
}

fn remove_record(handle: Handle, ids: &[u32]) -> GuestCommand {
    let mut payload = handle.to_le_bytes().to_vec();
    for id in ids {
        payload.extend_from_slice(&id.to_le_bytes());
    }
    GuestCommand {
        opcode: REMOVE,
        payload,
    }
}

fn translation(world: &World, entity: Entity) -> Option<[f32; 3]> {
    world
        .get::<Transform>(entity)
        .map(|t| t.translation.to_array())
}

fn transform_component() -> Vec<u8> {
    transform_component_at([1.0, 2.0, 3.0])
}

fn transform_component_at(translation: [f32; 3]) -> Vec<u8> {
    let t = transform::Transform {
        translation,
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    };
    let data = bytemuck::bytes_of(&t);
    let mut out = TRANSFORM_COMPONENT_ID.to_le_bytes().to_vec();
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn setup() -> (World, HandleTable, Vec<u8>) {
    let mut table = HandleTable::default();
    table.set_pool_ptr(Some(POOL_PTR));
    let mut memory = memory();
    table.service_pool(&mut memory);
    (World::new(), table, memory)
}

#[test]
fn spawn_binds_taken_handle_and_refills() {
    let (mut world, mut table, mut memory) = setup();
    let handle = take_top(&mut memory);

    sync_and_apply(
        &mut world,
        &mut memory,
        &mut table,
        &[spawn_record(handle, &transform_component())],
    );

    let entity = match table.resolve(handle, &world) {
        Some(e) => e,
        None => panic!("spawned handle {handle:?} did not resolve"),
    };
    let transform = world.get::<Transform>(entity).copied();
    assert_eq!(
        transform.map(|t| t.translation.to_array()),
        Some([1.0, 2.0, 3.0])
    );
    assert_eq!(
        u32::from_le_bytes([memory[0], memory[1], memory[2], memory[3]]) as usize,
        HANDLE_POOL_CAPACITY
    );
}

#[test]
fn bad_spawns_are_rejected_and_the_rest_still_apply() {
    let (mut world, mut table, mut memory) = setup();
    let baseline = world.entities().count_spawned();
    let first = take_top(&mut memory);
    let second = take_top(&mut memory);
    let untaken = {
        let at = 4;
        let mut bytes = [0; 8];
        bytes.copy_from_slice(&memory[at..at + 8]);
        Handle::from_le_bytes(bytes)
    };

    let records = [
        GuestCommand {
            opcode: SPAWN,
            payload: vec![1, 2, 3],
        },
        spawn_record(
            Handle {
                slot: 40_000,
                generation: 0,
            },
            &[],
        ),
        spawn_record(untaken, &[]),
        spawn_record(
            Handle {
                generation: 5,
                ..first
            },
            &[],
        ),
        spawn_record(first, &[]),
        spawn_record(first, &[]),
        spawn_record(second, &[0xff; 5]),
        GuestCommand {
            opcode: 0xdead,
            payload: vec![],
        },
    ];
    sync_and_apply(&mut world, &mut memory, &mut table, &records);

    assert_eq!(world.entities().count_spawned() - baseline, 2);
    assert!(table.resolve(first, &world).is_some());
    // malformed components still spawn the entity, they're just skipped
    assert!(table.resolve(second, &world).is_some());
    assert_eq!(table.state(untaken), Some(SlotState::Pooled));
}

#[test]
fn malformed_command_bytes_do_not_panic() {
    let mut seed: u32 = 0x1234_5678;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };

    let (mut world, mut table, mut memory) = setup();
    for _ in 0..2_000 {
        let len = (next() % 64) as usize;
        let mut buffer: Vec<u8> = (0..len).map(|_| next() as u8).collect();
        // bias towards known opcodes with small lengths so they
        // reach the handle checks
        if buffer.len() >= 8 && next() % 2 == 0 {
            let opcode = [SPAWN, DESPAWN, INSERT, REMOVE][next() as usize % 4];
            buffer[0..4].copy_from_slice(&opcode.to_le_bytes());
            let payload = (len as u32 - 8).min(next() % 24);
            buffer[4..8].copy_from_slice(&payload.to_le_bytes());
        }
        if let Ok(records) = parse_commands(&buffer) {
            sync_and_apply(&mut world, &mut memory, &mut table, &records);
        }
        // the guest may scribble over its pool between calls
        let at = (next() as usize) % memory.len();
        memory[at] = next() as u8;
    }
}

#[test]
fn truncated_buffers_are_rejected() {
    let mut buffer = SPAWN.to_le_bytes().to_vec();
    buffer.extend_from_slice(&100u32.to_le_bytes());
    buffer.extend_from_slice(&[0; 10]);
    assert!(parse_commands(&buffer).is_err());
    assert!(parse_commands(&buffer[..5]).is_err());
}

const GUEST: &str = r#"
(module
  (import "terobit_v1" "flush_commands" (func $flush (param i32 i32)))
  (memory (export "memory") 1)
  (global $len (mut i32) (i32.const 0))

  (func (export "_terobit_v1_handle_pool_ptr") (result i32) (i32.const 1024))
  (func (export "_terobit_v1_commands_ptr") (result i32) (i32.const 8192))
  (func (export "_terobit_v1_commands_len") (result i32) (global.get $len))
  (func (export "_terobit_v1_commands_clear") (global.set $len (i32.const 0)))

  ;; pops the top pool handle into $dst, like the SDK
  (func $pop (param $dst i32)
    (local $count i32)
    (local.set $count (i32.sub (i32.load (i32.const 1024)) (i32.const 1)))
    (i32.store (i32.const 1024) (local.get $count))
    (i64.store (local.get $dst)
      (i64.load (i32.add (i32.const 1028) (i32.mul (local.get $count) (i32.const 8))))))

  ;; one spawn record at the start of the buffer: opcode, len 8, handle
  (func $write_spawn
    (i32.store (i32.const 8192) (i32.const 0))
    (i32.store (i32.const 8196) (i32.const 8))
    (call $pop (i32.const 8200))
    (global.set $len (i32.const 16)))

  (func (export "_terobit_v1_main")
    (call $write_spawn)
    (call $flush (i32.const 8192) (global.get $len))
    (global.set $len (i32.const 0))
    (call $write_spawn))
)
"#;

#[test]
fn wasm_guest_spawns_via_flush_and_end_of_stage() {
    let engine = wasmtime::Engine::default();
    let mut linker = wasmtime::Linker::new(&engine);
    if let Err(e) = flush::link(&mut linker) {
        panic!("link flush_commands: {e:?}");
    }
    let module = match wasmtime::Module::new(&engine, GUEST) {
        Ok(m) => m,
        Err(e) => panic!("compile test guest: {e:?}"),
    };
    let mut store = wasmtime::Store::new(&engine, HostState::new());
    let instance = match linker.instantiate(&mut store, &module) {
        Ok(i) => i,
        Err(e) => panic!("instantiate test guest: {e:?}"),
    };

    if let Err(e) = init_pool(&instance, &mut store) {
        panic!("init pool: {e}");
    }
    assert_eq!(store.data().handles().live() as usize, HANDLE_POOL_CAPACITY);

    let last = (HANDLE_POOL_CAPACITY - 1) as u32;
    let flushed = Handle {
        slot: last,
        generation: 0,
    };
    // the flush refills the pool, so the second pop gets the freshly
    // allocated slot
    let end_of_stage = Handle {
        slot: last + 1,
        generation: 0,
    };

    let mut world = World::new();
    let baseline = world.entities().count_spawned();
    let main = match instance.get_typed_func::<(), ()>(&mut store, "_terobit_v1_main") {
        Ok(f) => f,
        Err(e) => panic!("no main: {e:?}"),
    };
    if let Err(e) = with_world(&mut store, &mut world, |store| main.call(store, ())) {
        panic!("main trapped: {e:?}");
    }

    let handles = store.data().handles();
    assert!(handles.resolve(flushed, &world).is_some());
    // not synced until the host applies the buffer
    assert_eq!(handles.state(end_of_stage), Some(SlotState::Pooled));
    assert_eq!(world.entities().count_spawned() - baseline, 1);

    if let Err(e) = read_and_apply_commands(&instance, &mut store, &mut world) {
        panic!("end of stage apply: {e}");
    }

    let handles = store.data().handles();
    assert!(handles.resolve(flushed, &world).is_some());
    assert!(handles.resolve(end_of_stage, &world).is_some());
    assert_ne!(
        handles.resolve(flushed, &world),
        handles.resolve(end_of_stage, &world)
    );
    assert_eq!(world.entities().count_spawned() - baseline, 2);
    assert_eq!(handles.live() as usize, HANDLE_POOL_CAPACITY + 2);
}

#[test]
fn despawn_removes_entity_and_frees_slot() {
    let (mut world, mut table, mut memory) = setup();
    let (handle, entity) = spawned(&mut world, &mut table, &mut memory);
    let live = table.live();

    sync_and_apply(
        &mut world,
        &mut memory,
        &mut table,
        &[despawn_record(handle)],
    );

    assert!(world.get_entity(entity).is_err());
    assert_eq!(table.state(handle), None);
    assert_eq!(table.resolve(handle, &world), None);
    // the pool was already full, so the slot waits on the free list for the
    // next refill, on the next generation
    assert_eq!(table.live(), live - 1);
    let next = Handle {
        slot: handle.slot,
        generation: handle.generation + 1,
    };
    assert_eq!(table.state(next), Some(SlotState::Free));
}

#[test]
fn stale_and_double_despawns_are_rejected() {
    let (mut world, mut table, mut memory) = setup();
    let (handle, _) = spawned(&mut world, &mut table, &mut memory);
    sync_and_apply(
        &mut world,
        &mut memory,
        &mut table,
        &[despawn_record(handle)],
    );

    // the slot comes back from the pool on the next generation and is bound
    // to a new entity; the old handle must not reach it
    let mut reused = None;
    while reused.is_none() {
        let (next, entity) = spawned(&mut world, &mut table, &mut memory);
        if next.slot == handle.slot {
            reused = Some((next, entity));
        }
    }
    let Some((reused, reused_entity)) = reused else {
        panic!("slot {} was never reused", handle.slot);
    };
    assert_eq!(reused.generation, handle.generation + 1);

    let baseline = world.entities().count_spawned();
    let live = table.live();
    sync_and_apply(
        &mut world,
        &mut memory,
        &mut table,
        &[despawn_record(handle), despawn_record(handle)],
    );
    assert_eq!(world.entities().count_spawned(), baseline);
    assert_eq!(table.live(), live);
    assert_eq!(table.resolve(reused, &world), Some(reused_entity));

    // double despawn of a live handle in one buffer: the second is stale
    sync_and_apply(
        &mut world,
        &mut memory,
        &mut table,
        &[despawn_record(reused), despawn_record(reused)],
    );
    assert!(world.get_entity(reused_entity).is_err());
    assert_eq!(world.entities().count_spawned(), baseline - 1);
}

#[test]
fn forged_unbound_and_wrong_length_despawns_are_rejected() {
    let (mut world, mut table, mut memory) = setup();
    let (handle, entity) = spawned(&mut world, &mut table, &mut memory);
    let taken = take_top(&mut memory);
    // marks `taken` reserved and refills, so `live` below is settled
    table.service_pool(&mut memory);
    let pooled = {
        let at = 4;
        let mut bytes = [0; 8];
        bytes.copy_from_slice(&memory[at..at + 8]);
        Handle::from_le_bytes(bytes)
    };
    let mut too_long = handle.to_le_bytes().to_vec();
    too_long.push(0);

    let baseline = world.entities().count_spawned();
    let live = table.live();
    let records = [
        despawn_record(Handle {
            slot: 40_000,
            generation: 0,
        }),
        despawn_record(Handle {
            generation: 9,
            ..handle
        }),
        // taken from the pool but never spawned
        despawn_record(taken),
        // still in the pool
        despawn_record(pooled),
        GuestCommand {
            opcode: DESPAWN,
            payload: vec![],
        },
        GuestCommand {
            opcode: DESPAWN,
            payload: handle.to_le_bytes()[..7].to_vec(),
        },
        GuestCommand {
            opcode: DESPAWN,
            payload: too_long,
        },
    ];
    sync_and_apply(&mut world, &mut memory, &mut table, &records);

    assert_eq!(world.entities().count_spawned(), baseline);
    assert_eq!(table.resolve(handle, &world), Some(entity));
    assert_eq!(table.state(taken), Some(SlotState::Reserved));
    assert_eq!(table.state(pooled), Some(SlotState::Pooled));
    assert_eq!(table.live(), live);
}

#[test]
fn despawn_of_entity_already_gone_still_frees_slot() {
    let (mut world, mut table, mut memory) = setup();
    let (handle, entity) = spawned(&mut world, &mut table, &mut memory);
    world.despawn(entity);

    sync_and_apply(
        &mut world,
        &mut memory,
        &mut table,
        &[despawn_record(handle)],
    );

    assert_eq!(table.state(handle), None);
    let next = Handle {
        slot: handle.slot,
        generation: handle.generation + 1,
    };
    assert_eq!(table.state(next), Some(SlotState::Free));
}

#[test]
fn spawn_then_despawn_in_one_buffer() {
    let (mut world, mut table, mut memory) = setup();
    let baseline = world.entities().count_spawned();
    let handle = take_top(&mut memory);

    sync_and_apply(
        &mut world,
        &mut memory,
        &mut table,
        &[
            spawn_record(handle, &transform_component()),
            despawn_record(handle),
            // already freed by the despawn above
            spawn_record(handle, &[]),
        ],
    );

    assert_eq!(world.entities().count_spawned(), baseline);
    assert_eq!(table.state(handle), None);
}

const DESPAWN_GUEST: &str = r#"
(module
  (import "terobit_v1" "flush_commands" (func $flush (param i32 i32)))
  (memory (export "memory") 1)
  (global $len (mut i32) (i32.const 0))

  (func (export "_terobit_v1_handle_pool_ptr") (result i32) (i32.const 1024))
  (func (export "_terobit_v1_commands_ptr") (result i32) (i32.const 8192))
  (func (export "_terobit_v1_commands_len") (result i32) (global.get $len))
  (func (export "_terobit_v1_commands_clear") (global.set $len (i32.const 0)))

  (func $pop (param $dst i32)
    (local $count i32)
    (local.set $count (i32.sub (i32.load (i32.const 1024)) (i32.const 1)))
    (i32.store (i32.const 1024) (local.get $count))
    (i64.store (local.get $dst)
      (i64.load (i32.add (i32.const 1028) (i32.mul (local.get $count) (i32.const 8))))))

  ;; spawn then despawn of the same handle: two records, 32 bytes
  (func $write_spawn_despawn
    (i32.store (i32.const 8192) (i32.const 0))
    (i32.store (i32.const 8196) (i32.const 8))
    (call $pop (i32.const 8200))
    (i32.store (i32.const 8208) (i32.const 1))
    (i32.store (i32.const 8212) (i32.const 8))
    (i64.store (i32.const 8216) (i64.load (i32.const 8200)))
    (global.set $len (i32.const 32)))

  (func (export "_terobit_v1_main")
    (call $write_spawn_despawn)
    (call $flush (i32.const 8192) (global.get $len))
    (global.set $len (i32.const 0))
    (call $write_spawn_despawn))
)
"#;

#[test]
fn wasm_guest_spawns_and_despawns_via_flush_and_end_of_stage() {
    let engine = wasmtime::Engine::default();
    let mut linker = wasmtime::Linker::new(&engine);
    if let Err(e) = flush::link(&mut linker) {
        panic!("link flush_commands: {e:?}");
    }
    let module = match wasmtime::Module::new(&engine, DESPAWN_GUEST) {
        Ok(m) => m,
        Err(e) => panic!("compile test guest: {e:?}"),
    };
    let mut store = wasmtime::Store::new(&engine, HostState::new());
    let instance = match linker.instantiate(&mut store, &module) {
        Ok(i) => i,
        Err(e) => panic!("instantiate test guest: {e:?}"),
    };
    if let Err(e) = init_pool(&instance, &mut store) {
        panic!("init pool: {e}");
    }

    let last = (HANDLE_POOL_CAPACITY - 1) as u32;
    let flushed = Handle {
        slot: last,
        generation: 0,
    };
    // the flush frees `flushed` and refills from the free list first
    let end_of_stage = Handle {
        slot: last,
        generation: 1,
    };

    let mut world = World::new();
    let baseline = world.entities().count_spawned();
    let main = match instance.get_typed_func::<(), ()>(&mut store, "_terobit_v1_main") {
        Ok(f) => f,
        Err(e) => panic!("no main: {e:?}"),
    };
    if let Err(e) = with_world(&mut store, &mut world, |store| main.call(store, ())) {
        panic!("main trapped: {e:?}");
    }

    let handles = store.data().handles();
    assert_eq!(handles.state(flushed), None);
    assert_eq!(handles.state(end_of_stage), Some(SlotState::Pooled));
    assert_eq!(world.entities().count_spawned(), baseline);

    if let Err(e) = read_and_apply_commands(&instance, &mut store, &mut world) {
        panic!("end of stage apply: {e}");
    }

    let handles = store.data().handles();
    assert_eq!(handles.state(end_of_stage), None);
    assert_eq!(world.entities().count_spawned(), baseline);
    assert_eq!(handles.live() as usize, HANDLE_POOL_CAPACITY);
}

#[test]
fn insert_adds_and_replaces_components() {
    let (mut world, mut table, mut memory) = setup();
    let (handle, entity) = spawned(&mut world, &mut table, &mut memory);
    assert_eq!(translation(&world, entity), None);

    sync_and_apply(
        &mut world,
        &mut memory,
        &mut table,
        &[insert_record(handle, &transform_component())],
    );
    assert_eq!(translation(&world, entity), Some([1.0, 2.0, 3.0]));

    sync_and_apply(
        &mut world,
        &mut memory,
        &mut table,
        &[insert_record(
            handle,
            &transform_component_at([4.0, 5.0, 6.0]),
        )],
    );
    assert_eq!(translation(&world, entity), Some([4.0, 5.0, 6.0]));
    // an insert doesn't touch the slot
    assert_eq!(table.state(handle), Some(SlotState::Bound(entity)));
}

#[test]
fn remove_drops_components_and_ignores_missing_ones() {
    let (mut world, mut table, mut memory) = setup();
    let handle = take_top(&mut memory);
    sync_and_apply(
        &mut world,
        &mut memory,
        &mut table,
        &[spawn_record(handle, &transform_component())],
    );
    let Some(entity) = table.resolve(handle, &world) else {
        panic!("spawned handle {handle:?} did not resolve");
    };

    sync_and_apply(
        &mut world,
        &mut memory,
        &mut table,
        &[
            remove_record(handle, &[TRANSFORM_COMPONENT_ID]),
            // already gone, and an empty list: both fine
            remove_record(handle, &[TRANSFORM_COMPONENT_ID]),
            remove_record(handle, &[]),
        ],
    );
    assert_eq!(translation(&world, entity), None);
    assert!(world.get_entity(entity).is_ok());
    assert_eq!(table.state(handle), Some(SlotState::Bound(entity)));
}

#[test]
fn bad_inserts_and_removes_are_rejected() {
    let (mut world, mut table, mut memory) = setup();
    let handle = take_top(&mut memory);
    sync_and_apply(
        &mut world,
        &mut memory,
        &mut table,
        &[spawn_record(handle, &transform_component())],
    );
    let Some(entity) = table.resolve(handle, &world) else {
        panic!("spawned handle {handle:?} did not resolve");
    };
    let (despawned, _) = spawned(&mut world, &mut table, &mut memory);
    sync_and_apply(
        &mut world,
        &mut memory,
        &mut table,
        &[despawn_record(despawned)],
    );
    let taken = take_top(&mut memory);
    table.service_pool(&mut memory);
    let pooled = {
        let at = 4;
        let mut bytes = [0; 8];
        bytes.copy_from_slice(&memory[at..at + 8]);
        Handle::from_le_bytes(bytes)
    };

    let forged = Handle {
        slot: 40_000,
        generation: 0,
    };
    let wrong_generation = Handle {
        generation: 9,
        ..handle
    };
    let mut bad_ids = handle.to_le_bytes().to_vec();
    bad_ids.extend_from_slice(&TRANSFORM_COMPONENT_ID.to_le_bytes());
    bad_ids.push(0);

    let baseline = world.entities().count_spawned();
    let live = table.live();
    let other = transform_component_at([7.0, 7.0, 7.0]);
    let mut records = Vec::new();
    for bad in [forged, wrong_generation, despawned, taken, pooled] {
        records.push(insert_record(bad, &other));
        records.push(remove_record(bad, &[TRANSFORM_COMPONENT_ID]));
    }
    records.extend([
        GuestCommand {
            opcode: INSERT,
            payload: vec![1, 2, 3],
        },
        GuestCommand {
            opcode: REMOVE,
            payload: handle.to_le_bytes()[..7].to_vec(),
        },
        // a whole handle but a torn id list: nothing is removed
        GuestCommand {
            opcode: REMOVE,
            payload: bad_ids,
        },
    ]);
    sync_and_apply(&mut world, &mut memory, &mut table, &records);

    assert_eq!(translation(&world, entity), Some([1.0, 2.0, 3.0]));
    assert_eq!(world.entities().count_spawned(), baseline);
    assert_eq!(table.live(), live);
    assert_eq!(table.state(taken), Some(SlotState::Reserved));
    assert_eq!(table.state(pooled), Some(SlotState::Pooled));
}

#[test]
fn unknown_and_malformed_components_do_not_reject_the_entity() {
    let (mut world, mut table, mut memory) = setup();
    let (handle, entity) = spawned(&mut world, &mut table, &mut memory);

    let mut unknown_then_transform = 0xbeefu32.to_le_bytes().to_vec();
    unknown_then_transform.extend_from_slice(&2u32.to_le_bytes());
    unknown_then_transform.extend_from_slice(&[0, 0]);
    unknown_then_transform.extend_from_slice(&transform_component());

    sync_and_apply(
        &mut world,
        &mut memory,
        &mut table,
        &[
            insert_record(handle, &unknown_then_transform),
            insert_record(handle, &[0xff; 5]),
            remove_record(handle, &[0xbeef]),
        ],
    );
    assert_eq!(translation(&world, entity), Some([1.0, 2.0, 3.0]));
    assert_eq!(table.state(handle), Some(SlotState::Bound(entity)));
}

#[test]
fn insert_and_remove_on_entity_already_gone_change_nothing() {
    let (mut world, mut table, mut memory) = setup();
    let (handle, entity) = spawned(&mut world, &mut table, &mut memory);
    world.despawn(entity);
    let baseline = world.entities().count_spawned();

    sync_and_apply(
        &mut world,
        &mut memory,
        &mut table,
        &[
            insert_record(handle, &transform_component()),
            remove_record(handle, &[TRANSFORM_COMPONENT_ID]),
        ],
    );

    assert!(world.get_entity(entity).is_err());
    assert_eq!(world.entities().count_spawned(), baseline);
    // still bound: only a despawn frees the slot
    assert_eq!(table.state(handle), Some(SlotState::Bound(entity)));
}

#[test]
fn spawn_insert_remove_despawn_in_one_buffer() {
    let (mut world, mut table, mut memory) = setup();
    let first = take_top(&mut memory);
    let second = take_top(&mut memory);

    sync_and_apply(
        &mut world,
        &mut memory,
        &mut table,
        &[
            spawn_record(first, &[]),
            insert_record(first, &transform_component()),
            spawn_record(second, &transform_component()),
            remove_record(second, &[TRANSFORM_COMPONENT_ID]),
            insert_record(second, &transform_component_at([4.0, 5.0, 6.0])),
            despawn_record(second),
            // freed by the despawn above
            insert_record(second, &transform_component()),
        ],
    );

    let Some(entity) = table.resolve(first, &world) else {
        panic!("spawned handle {first:?} did not resolve");
    };
    assert_eq!(translation(&world, entity), Some([1.0, 2.0, 3.0]));
    assert_eq!(table.state(second), None);
}

fn component<T: bytemuck::Pod>(id: u32, value: T) -> Vec<u8> {
    let data = bytemuck::bytes_of(&value);
    let mut out = id.to_le_bytes().to_vec();
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn mesh_component(shape: u32, size: [f32; 3]) -> Vec<u8> {
    component(MESH_COMPONENT_ID, mesh::Mesh { shape, size })
}

fn color_component(rgba: [f32; 4]) -> Vec<u8> {
    component(COLOR_COMPONENT_ID, color::Color { rgba })
}

fn camera_component(fov_y: f32, near: f32, far: f32) -> Vec<u8> {
    component(CAMERA_COMPONENT_ID, camera::Camera { fov_y, near, far })
}

fn light_component(color: [f32; 3], illuminance: f32, shadows: u32) -> Vec<u8> {
    component(
        DIRECTIONAL_LIGHT_COMPONENT_ID,
        light::DirectionalLight {
            color,
            illuminance,
            shadows,
        },
    )
}

/// Spawns one entity with `components` and returns it.
fn spawn_with(
    world: &mut World,
    table: &mut HandleTable,
    memory: &mut [u8],
    components: &[u8],
) -> (Handle, Entity) {
    let handle = take_top(memory);
    sync_and_apply(world, memory, table, &[spawn_record(handle, components)]);
    match table.resolve(handle, world) {
        Some(entity) => (handle, entity),
        None => panic!("spawned handle {handle:?} did not resolve"),
    }
}

#[test]
fn render_components_decode_onto_entities() {
    let (mut world, mut table, mut memory) = setup();

    let mut cube = mesh_component(MESH_SHAPE_CUBOID, [1.0, 2.0, 3.0]);
    cube.extend(color_component([0.5, 0.25, 1.0, 1.0]));
    let (_, cube) = spawn_with(&mut world, &mut table, &mut memory, &cube);
    let (_, sphere) = spawn_with(
        &mut world,
        &mut table,
        &mut memory,
        &mesh_component(MESH_SHAPE_SPHERE, [2.0, -1.0, f32::NAN]),
    );
    let (_, plane) = spawn_with(
        &mut world,
        &mut table,
        &mut memory,
        &mesh_component(MESH_SHAPE_PLANE, [4.0, 0.0, 6.0]),
    );
    let (_, camera) = spawn_with(
        &mut world,
        &mut table,
        &mut memory,
        &camera_component(1.0, 0.5, 50.0),
    );
    let (_, light) = spawn_with(
        &mut world,
        &mut table,
        &mut memory,
        &light_component([1.0, 0.5, 0.0], 2_000.0, 1),
    );

    assert_eq!(
        world.get::<ScriptMesh>(cube),
        Some(&ScriptMesh(MeshShape::Cuboid(Vec3::new(1.0, 2.0, 3.0))))
    );
    assert_eq!(
        world.get::<ScriptColor>(cube),
        Some(&ScriptColor([0.5, 0.25, 1.0, 1.0]))
    );
    // only the sizes a shape uses are checked
    assert_eq!(
        world.get::<ScriptMesh>(sphere),
        Some(&ScriptMesh(MeshShape::Sphere { radius: 2.0 }))
    );
    assert_eq!(
        world.get::<ScriptMesh>(plane),
        Some(&ScriptMesh(MeshShape::Plane {
            width: 4.0,
            depth: 6.0
        }))
    );

    assert!(world.get::<Camera3d>(camera).is_some());
    match world.get::<Projection>(camera) {
        Some(Projection::Perspective(p)) => {
            assert_eq!((p.fov, p.near, p.far), (1.0, 0.5, 50.0));
        }
        other => panic!("camera projection is {other:?}"),
    }

    match world.get::<DirectionalLight>(light) {
        Some(l) => {
            assert_eq!(l.illuminance, 2_000.0);
            assert!(l.shadow_maps_enabled);
        }
        None => panic!("light has no DirectionalLight"),
    }
}

#[test]
fn bad_render_components_are_skipped_but_the_entity_stays() {
    let (mut world, mut table, mut memory) = setup();

    let bad_meshes = [
        mesh_component(7, [1.0, 1.0, 1.0]),
        mesh_component(MESH_SHAPE_CUBOID, [1.0, 0.0, 1.0]),
        mesh_component(MESH_SHAPE_CUBOID, [1.0, f32::INFINITY, 1.0]),
        mesh_component(MESH_SHAPE_SPHERE, [-1.0, 0.0, 0.0]),
        mesh_component(MESH_SHAPE_PLANE, [1.0, 1.0, f32::NAN]),
        component(MESH_COMPONENT_ID, [0u8; 15]),
    ];
    for bad in &bad_meshes {
        let (_, entity) = spawn_with(&mut world, &mut table, &mut memory, bad);
        assert!(world.get::<ScriptMesh>(entity).is_none(), "{bad:?}");
    }

    for rgba in [[f32::NAN, 0.0, 0.0, 1.0], [1.0, -0.1, 0.0, 1.0]] {
        let (_, entity) = spawn_with(&mut world, &mut table, &mut memory, &color_component(rgba));
        assert!(world.get::<ScriptColor>(entity).is_none(), "{rgba:?}");
    }

    let pi = core::f32::consts::PI;
    for (fov, near, far) in [
        (0.0, 0.1, 10.0),
        (pi, 0.1, 10.0),
        (1.0, 0.0, 10.0),
        (1.0, 5.0, 5.0),
        (1.0, 0.1, f32::INFINITY),
    ] {
        let (_, entity) = spawn_with(
            &mut world,
            &mut table,
            &mut memory,
            &camera_component(fov, near, far),
        );
        assert!(
            world.get::<Camera3d>(entity).is_none(),
            "{fov} {near} {far}"
        );
    }

    for (color, illuminance, shadows) in [
        ([1.0, 1.0, 1.0], -1.0, 0),
        ([1.0, f32::NAN, 1.0], 1.0, 0),
        ([1.0, 1.0, 1.0], 1.0, 2),
    ] {
        let (_, entity) = spawn_with(
            &mut world,
            &mut table,
            &mut memory,
            &light_component(color, illuminance, shadows),
        );
        assert!(world.get::<DirectionalLight>(entity).is_none());
    }
}

#[test]
fn render_components_can_be_removed() {
    let (mut world, mut table, mut memory) = setup();
    let mut all = mesh_component(MESH_SHAPE_CUBOID, [1.0; 3]);
    all.extend(color_component([1.0; 4]));
    all.extend(camera_component(1.0, 0.1, 10.0));
    all.extend(light_component([1.0; 3], 1.0, 0));
    let (handle, entity) = spawn_with(&mut world, &mut table, &mut memory, &all);
    assert!(world.get::<Camera3d>(entity).is_some());

    sync_and_apply(
        &mut world,
        &mut memory,
        &mut table,
        &[remove_record(
            handle,
            &[
                MESH_COMPONENT_ID,
                COLOR_COMPONENT_ID,
                CAMERA_COMPONENT_ID,
                DIRECTIONAL_LIGHT_COMPONENT_ID,
            ],
        )],
    );

    assert!(world.get::<ScriptMesh>(entity).is_none());
    assert!(world.get::<ScriptColor>(entity).is_none());
    assert!(world.get::<Camera3d>(entity).is_none());
    assert!(world.get::<Projection>(entity).is_none());
    assert!(world.get::<DirectionalLight>(entity).is_none());
    assert!(world.get_entity(entity).is_ok());
}

fn mesh_handle(world: &World, entity: Entity) -> Option<bevy::asset::AssetId<Mesh>> {
    world.get::<Mesh3d>(entity).map(|m| m.0.id())
}

fn material(world: &World, entity: Entity) -> Option<[f32; 4]> {
    let handle = world.get::<MeshMaterial3d<StandardMaterial>>(entity)?;
    let materials = world.get_resource::<Assets<StandardMaterial>>()?;
    let m = materials.get(&handle.0)?;
    let c = m.base_color.to_srgba();
    Some([c.red, c.green, c.blue, c.alpha])
}

#[test]
fn render_system_builds_shares_and_updates_assets() {
    let (mut world, mut table, mut memory) = setup();
    world.init_resource::<Assets<Mesh>>();
    world.init_resource::<Assets<StandardMaterial>>();
    world.init_resource::<ScriptRenderCache>();
    let system = world.register_system(apply_script_render);
    let run = |world: &mut World| {
        if let Err(e) = world.run_system(system) {
            panic!("render system failed: {e}");
        }
    };

    let cube = mesh_component(MESH_SHAPE_CUBOID, [1.0; 3]);
    let (_, plain) = spawn_with(&mut world, &mut table, &mut memory, &cube);
    let mut red_cube = cube.clone();
    red_cube.extend(color_component([1.0, 0.0, 0.0, 1.0]));
    let (_, red) = spawn_with(&mut world, &mut table, &mut memory, &red_cube);
    let (red_handle, red_too) = spawn_with(&mut world, &mut table, &mut memory, &red_cube);
    run(&mut world);

    assert_eq!(material(&world, plain), Some([1.0, 1.0, 1.0, 1.0]));
    assert_eq!(material(&world, red), Some([1.0, 0.0, 0.0, 1.0]));
    // same shape and color share one asset each
    assert!(mesh_handle(&world, plain).is_some());
    assert_eq!(mesh_handle(&world, plain), mesh_handle(&world, red));
    assert_eq!(
        world
            .get::<MeshMaterial3d<StandardMaterial>>(red)
            .map(|m| m.0.id()),
        world
            .get::<MeshMaterial3d<StandardMaterial>>(red_too)
            .map(|m| m.0.id())
    );
    assert_eq!(world.resource::<Assets<Mesh>>().len(), 1);
    assert_eq!(world.resource::<Assets<StandardMaterial>>().len(), 2);

    // recolor, then drop the color: back to white, mesh untouched
    let mesh_before = mesh_handle(&world, red_too);
    sync_and_apply(
        &mut world,
        &mut memory,
        &mut table,
        &[insert_record(
            red_handle,
            &color_component([0.0, 0.0, 1.0, 1.0]),
        )],
    );
    run(&mut world);
    assert_eq!(material(&world, red_too), Some([0.0, 0.0, 1.0, 1.0]));
    assert_eq!(mesh_handle(&world, red_too), mesh_before);

    sync_and_apply(
        &mut world,
        &mut memory,
        &mut table,
        &[remove_record(red_handle, &[COLOR_COMPONENT_ID])],
    );
    run(&mut world);
    assert_eq!(material(&world, red_too), Some([1.0, 1.0, 1.0, 1.0]));

    // a new shape gets its own mesh
    sync_and_apply(
        &mut world,
        &mut memory,
        &mut table,
        &[insert_record(
            red_handle,
            &mesh_component(MESH_SHAPE_SPHERE, [1.0, 0.0, 0.0]),
        )],
    );
    run(&mut world);
    assert_ne!(mesh_handle(&world, red_too), mesh_before);
    assert_eq!(world.resource::<Assets<Mesh>>().len(), 2);
}

#[test]
fn render_system_without_asset_stores_does_nothing() {
    let (mut world, mut table, mut memory) = setup();
    world.init_resource::<ScriptRenderCache>();
    let (_, entity) = spawn_with(
        &mut world,
        &mut table,
        &mut memory,
        &mesh_component(MESH_SHAPE_CUBOID, [1.0; 3]),
    );
    let system = world.register_system(apply_script_render);
    if let Err(e) = world.run_system(system) {
        panic!("render system failed: {e}");
    }
    assert!(world.get::<ScriptMesh>(entity).is_some());
    assert!(world.get::<Mesh3d>(entity).is_none());
}
