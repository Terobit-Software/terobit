//! Real wasm guests (hand written WAT): the flush and end of stage paths, the
//! command status they write, and despawn and contact notice delivery.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]

use terobit_v1_abi::{
    commands::{CommandStatus, DESPAWN, STATUS_UNKNOWN_HANDLE, STATUS_UNKNOWN_OPCODE},
    handles::{HANDLE_POOL_CAPACITY, Handle, NULL_HANDLE},
    notices::{
        CONTACT_NOTICE_CAPACITY, CONTACT_NOTICES_LEN, CONTACT_REMOVED, CONTACT_STOPPED,
        ContactEvent, ContactNotices, DESPAWN_NOTICE_CAPACITY, DESPAWN_NOTICES_LEN, DespawnNotices,
    },
};

use super::*;
use crate::{
    commands::read_and_apply_commands,
    handles::init_pool,
    host::{flush, mirror, query, state::with_world},
    owned::{ModuleDespawnLog, on_module_owned_removed},
    update::deliver_notices,
};

const STATUS_PTR: usize = 4096;
const NOTICES_PTR: usize = 4608;
const FLUSH_RESULT: usize = 6000;

/// Shared guest layout: pool at 1024, status at 4096, notices at 4608 (or
/// wherever `$notices` points), commands at 8192. `$pop` takes the top pool
/// handle like the SDK.
fn guest(main: &str) -> String {
    format!(
        r#"
(module
  (import "terobit_v1" "flush_commands" (func $flush (param i32 i32) (result i32)))
  (memory (export "memory") 1)
  (global $len (mut i32) (i32.const 0))
  (global $notices (mut i32) (i32.const {NOTICES_PTR}))

  (func (export "_terobit_v1_handle_pool_ptr") (result i32) (i32.const 1024))
  (func (export "_terobit_v1_command_status_ptr") (result i32) (i32.const {STATUS_PTR}))
  (func (export "_terobit_v1_despawn_notices_ptr") (result i32) (global.get $notices))
  (func (export "set_notices_ptr") (param i32) (global.set $notices (local.get 0)))
  (func (export "_terobit_v1_commands_ptr") (result i32) (i32.const 8192))
  (func (export "_terobit_v1_commands_len") (result i32) (global.get $len))
  (func (export "_terobit_v1_commands_clear") (global.set $len (i32.const 0)))

  (func $pop (param $dst i32)
    (local $count i32)
    (local.set $count (i32.sub (i32.load (i32.const 1024)) (i32.const 1)))
    (i32.store (i32.const 1024) (local.get $count))
    (i64.store (local.get $dst)
      (i64.load (i32.add (i32.const 1028) (i32.mul (local.get $count) (i32.const 8))))))

  ;; appends a spawn of a fresh pool handle, returns where the handle is
  (func $spawn (result i32)
    (local $at i32)
    (local.set $at (i32.add (i32.const 8192) (global.get $len)))
    (i32.store (local.get $at) (i32.const 0))
    (i32.store (i32.add (local.get $at) (i32.const 4)) (i32.const 8))
    (call $pop (i32.add (local.get $at) (i32.const 8)))
    (global.set $len (i32.add (global.get $len) (i32.const 16)))
    (i32.add (local.get $at) (i32.const 8)))

  ;; appends a despawn of the handle at $src
  (func $despawn (param $src i32)
    (local $at i32)
    (local.set $at (i32.add (i32.const 8192) (global.get $len)))
    (i32.store (local.get $at) (i32.const 1))
    (i32.store (i32.add (local.get $at) (i32.const 4)) (i32.const 8))
    (i64.store (i32.add (local.get $at) (i32.const 8)) (i64.load (local.get $src)))
    (global.set $len (i32.add (global.get $len) (i32.const 16))))

  ;; appends an empty record with an opcode no host knows
  (func $unknown
    (local $at i32)
    (local.set $at (i32.add (i32.const 8192) (global.get $len)))
    (i32.store (local.get $at) (i32.const 99))
    (i32.store (i32.add (local.get $at) (i32.const 4)) (i32.const 0))
    (global.set $len (i32.add (global.get $len) (i32.const 8))))

  (func $flush_now
    (i32.store (i32.const {FLUSH_RESULT}) (call $flush (i32.const 8192) (global.get $len)))
    (global.set $len (i32.const 0)))

  (func (export "_terobit_v1_main") {main})
)
"#
    )
}

struct Guest {
    store: wasmtime::Store<HostState>,
    instance: wasmtime::Instance,
    world: World,
}

impl Guest {
    fn new(main: &str) -> Self {
        Self::from_wat(&guest(main))
    }

    /// A guest from a whole module, with the flush and DIRECT query calls
    /// linked.
    fn from_wat(wat: &str) -> Self {
        let engine = wasmtime::Engine::default();
        let mut linker = wasmtime::Linker::new(&engine);
        if let Err(e) = flush::link(&mut linker) {
            panic!("link flush_commands: {e:?}");
        }
        if let Err(e) = query::link(&mut linker) {
            panic!("link query calls: {e:?}");
        }
        if let Err(e) = mirror::link(&mut linker) {
            panic!("link mirror calls: {e:?}");
        }
        let module = match wasmtime::Module::new(&engine, wat) {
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
        let mut world = World::new();
        world.init_resource::<ModuleDespawnLog>();
        world.add_observer(on_module_owned_removed);
        world.add_observer(crate::owned::on_foreign_held_removed);
        world.init_resource::<crate::contacts::ContactRouting>();
        world.add_observer(crate::contacts::on_owned_collider_removed);
        Self {
            store,
            instance,
            world,
        }
    }

    fn call(&mut self, name: &str) {
        let func = match self
            .instance
            .get_typed_func::<(), ()>(&mut self.store, name)
        {
            Ok(f) => f,
            Err(e) => panic!("no `{name}`: {e:?}"),
        };
        if let Err(e) = with_world(&mut self.store, &mut self.world, |store| {
            func.call(store, ())
        }) {
            panic!("`{name}` trapped: {e:?}");
        }
    }

    /// A whole stage the way `call_entrypoint` runs it: sync mirrors, call
    /// `name`, write mirrors back, apply commands.
    fn stage(&mut self, name: &str) {
        if let Err(e) = mirror::sync_instance(&self.instance, &mut self.store, &mut self.world) {
            panic!("mirror sync trapped: {e}");
        }
        self.call(name);
        mirror::writeback_instance(&self.instance, &mut self.store, &mut self.world);
        self.end_of_stage();
    }

    fn end_of_stage(&mut self) {
        if let Err(e) = read_and_apply_commands(&self.instance, &mut self.store, &mut self.world) {
            panic!("end of stage apply: {e}");
        }
    }

    fn read_i32(&mut self, at: usize) -> i32 {
        bytemuck::pod_read_unaligned(&self.memory()[at..at + 4])
    }

    fn memory(&mut self) -> &[u8] {
        match self.instance.get_memory(&mut self.store, "memory") {
            Some(memory) => memory.data(&self.store),
            None => panic!("test guest has no memory"),
        }
    }

    fn status(&mut self) -> CommandStatus {
        bytemuck::pod_read_unaligned(&self.memory()[STATUS_PTR..STATUS_PTR + 12])
    }

    fn flush_result(&mut self) -> i32 {
        bytemuck::pod_read_unaligned(&self.memory()[FLUSH_RESULT..FLUSH_RESULT + 4])
    }

    fn notices(&mut self) -> DespawnNotices {
        bytemuck::pod_read_unaligned(&self.memory()[NOTICES_PTR..NOTICES_PTR + DESPAWN_NOTICES_LEN])
    }

    fn handles(&self) -> &HandleTable {
        self.store.data().handles()
    }
}

/// The handle `n` pops from a freshly filled pool hand out, counting from 0.
fn popped(n: u32) -> Handle {
    Handle {
        slot: HANDLE_POOL_CAPACITY as u32 - 1 - n,
        generation: 0,
    }
}

#[test]
fn guest_spawns_via_flush_and_end_of_stage() {
    let mut g = Guest::new("(drop (call $spawn)) (call $flush_now) (drop (call $spawn))");
    let baseline = g.world.entities().count_spawned();

    g.call("_terobit_v1_main");
    assert_eq!(g.flush_result(), 0);
    assert_eq!(g.status(), CommandStatus::OK);
    let flushed = popped(0);
    // the flush refilled the pool, so the second pop got a fresh slot
    let end_of_stage = Handle {
        slot: HANDLE_POOL_CAPACITY as u32,
        generation: 0,
    };
    assert!(g.handles().resolve(flushed, &g.world).is_some());
    assert_eq!(g.handles().state(end_of_stage), Some(SlotState::Pooled));
    assert_eq!(g.world.entities().count_spawned() - baseline, 1);

    g.end_of_stage();
    assert_eq!(g.status(), CommandStatus::OK);
    assert!(g.handles().resolve(end_of_stage, &g.world).is_some());
    assert_eq!(g.world.entities().count_spawned() - baseline, 2);
    assert_eq!(g.handles().live() as usize, HANDLE_POOL_CAPACITY + 2);
}

#[test]
fn guest_spawns_and_despawns_in_one_buffer_via_both_paths() {
    let mut g =
        Guest::new("(call $despawn (call $spawn)) (call $flush_now) (call $despawn (call $spawn))");
    let baseline = g.world.entities().count_spawned();

    g.call("_terobit_v1_main");
    assert_eq!(g.flush_result(), 0);
    assert_eq!(g.handles().state(popped(0)), None);
    g.end_of_stage();

    assert_eq!(g.status(), CommandStatus::OK);
    assert_eq!(g.world.entities().count_spawned(), baseline);
    assert_eq!(g.handles().live() as usize, HANDLE_POOL_CAPACITY);
    assert!(g.store.data().notices().is_empty());
}

#[test]
fn both_paths_report_the_failing_record_and_reject_the_whole_buffer() {
    // flush: a good spawn, then an unknown opcode. end of stage: a good spawn,
    // then a despawn of a forged handle.
    let mut g = Guest::new(
        "(drop (call $spawn)) (call $unknown) (call $flush_now)
         (drop (call $spawn))
         (i64.store (i32.const 7000) (i64.const 40000))
         (call $despawn (i32.const 7000))",
    );
    let baseline = g.world.entities().count_spawned();

    g.call("_terobit_v1_main");
    assert_eq!(g.flush_result(), STATUS_UNKNOWN_OPCODE as i32);
    assert_eq!(
        g.status(),
        CommandStatus {
            code: STATUS_UNKNOWN_OPCODE,
            record: 1,
            opcode: 99,
        }
    );
    assert_eq!(g.handles().state(popped(0)), None);

    g.end_of_stage();
    assert_eq!(
        g.status(),
        CommandStatus {
            code: STATUS_UNKNOWN_HANDLE,
            record: 1,
            opcode: DESPAWN,
        }
    );
    assert_eq!(g.world.entities().count_spawned(), baseline);
    // neither rejected spawn kept its handle
    assert_eq!(g.handles().live() as usize, HANDLE_POOL_CAPACITY);
}

#[test]
fn notices_are_written_before_a_stage_then_cleared() {
    let mut g = Guest::new("(drop (call $spawn)) (drop (call $spawn))");
    g.call("_terobit_v1_main");
    g.end_of_stage();
    let first = popped(0);
    let Some(entity) = g.handles().resolve(first, &g.world) else {
        panic!("spawned handle did not resolve");
    };

    g.world.despawn(entity);
    deliver_notices(&g.instance, &mut g.store, &mut g.world);

    let notices = g.notices();
    assert_eq!((notices.count, notices.overflow), (1, 0));
    assert_eq!(notices.handles[0], first);
    assert_eq!(g.handles().state(first), None);

    // the next stage's buffer replaces it
    deliver_notices(&g.instance, &mut g.store, &mut g.world);
    assert_eq!(g.notices(), DespawnNotices::EMPTY);
}

#[test]
fn notice_overflow_spills_into_the_next_stage() {
    let mut g = Guest::new("");
    let total = DESPAWN_NOTICE_CAPACITY as u32 + 5;
    for slot in 0..total {
        g.store.data_mut().notices.push(Handle {
            slot,
            generation: 3,
        });
    }

    deliver_notices(&g.instance, &mut g.store, &mut g.world);
    let first = g.notices();
    assert_eq!(first.count as usize, DESPAWN_NOTICE_CAPACITY);
    assert_eq!(first.overflow, 1);

    deliver_notices(&g.instance, &mut g.store, &mut g.world);
    let second = g.notices();
    assert_eq!((second.count, second.overflow), (5, 0));
    assert_eq!(
        second.handles[4],
        Handle {
            slot: total - 1,
            generation: 3,
        }
    );
}

#[test]
fn a_bad_notice_pointer_keeps_notices_queued_and_does_not_panic() {
    let mut g = Guest::new("");
    g.store.data_mut().notices.push(Handle {
        slot: 1,
        generation: 1,
    });
    let set = match g
        .instance
        .get_typed_func::<i32, ()>(&mut g.store, "set_notices_ptr")
    {
        Ok(f) => f,
        Err(e) => panic!("no setter: {e:?}"),
    };
    for ptr in [-1, -8, 65_536 - 8] {
        if let Err(e) = set.call(&mut g.store, ptr) {
            panic!("setter trapped: {e:?}");
        }
        deliver_notices(&g.instance, &mut g.store, &mut g.world);
        assert_eq!(g.store.data().notices().len(), 1);
    }
}

/// A guest that spawns three cubes in `main`, then in `move` finds its
/// entities with a `Write<Transform>` query and lifts each one by 1.
fn mover() -> String {
    r#"
(module
  (import "terobit_v1" "flush_commands" (func $flush (param i32 i32) (result i32)))
  (import "terobit_v1" "query_register" (func $register (param i32 i32) (result i32)))
  (import "terobit_v1" "view_bind" (func $bind (param i32) (result i32)))
  (import "terobit_v1" "get" (func $get (param i32 i32 i32 i32 i32) (result i32)))
  (import "terobit_v1" "set" (func $set (param i32 i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 1)
  (global $len (mut i32) (i32.const 0))

  (func (export "_terobit_v1_handle_pool_ptr") (result i32) (i32.const 1024))
  (func (export "_terobit_v1_command_status_ptr") (result i32) (i32.const 4096))
  (func (export "_terobit_v1_commands_ptr") (result i32) (i32.const 8192))
  (func (export "_terobit_v1_commands_len") (result i32) (global.get $len))
  (func (export "_terobit_v1_commands_clear") (global.set $len (i32.const 0)))

  (func $pop (param $dst i32)
    (local $count i32)
    (local.set $count (i32.sub (i32.load (i32.const 1024)) (i32.const 1)))
    (i32.store (i32.const 1024) (local.get $count))
    (i64.store (local.get $dst)
      (i64.load (i32.add (i32.const 1028) (i32.mul (local.get $count) (i32.const 8))))))

  ;; SPAWN with one Transform at (x, 0, 0)
  (func $spawn_at (param $x f32)
    (local $at i32)
    (local.set $at (i32.add (i32.const 8192) (global.get $len)))
    (i32.store (local.get $at) (i32.const 0))
    (i32.store offset=4 (local.get $at) (i32.const 56))
    (call $pop (i32.add (local.get $at) (i32.const 8)))
    (i32.store offset=16 (local.get $at) (i32.const 1))
    (i32.store offset=20 (local.get $at) (i32.const 40))
    (f32.store offset=24 (local.get $at) (local.get $x))
    (f32.store offset=28 (local.get $at) (f32.const 0))
    (f32.store offset=32 (local.get $at) (f32.const 0))
    (f32.store offset=36 (local.get $at) (f32.const 0))
    (f32.store offset=40 (local.get $at) (f32.const 0))
    (f32.store offset=44 (local.get $at) (f32.const 0))
    (f32.store offset=48 (local.get $at) (f32.const 1))
    (f32.store offset=52 (local.get $at) (f32.const 1))
    (f32.store offset=56 (local.get $at) (f32.const 1))
    (f32.store offset=60 (local.get $at) (f32.const 1))
    (global.set $len (i32.add (global.get $len) (i32.const 64))))

  ;; Write<Transform>, registered every call: the same id comes back
  (func $query (result i32)
    (i32.store (i32.const 12000) (i32.const 2))
    (i32.store (i32.const 12004) (i32.const 1))
    (call $register (i32.const 12000) (i32.const 8)))

  (func (export "_terobit_v1_main")
    (call $spawn_at (f32.const 0))
    (call $spawn_at (f32.const 2))
    (call $spawn_at (f32.const 4)))

  ;; 6100: query id, 6104: rows, 6108: every get and set code or'd together
  (func (export "move")
    (local $q i32) (local $rows i32) (local $i i32) (local $err i32)
    (local.set $q (call $query))
    (local.set $rows (call $bind (local.get $q)))
    (block $done
      (loop $next
        (br_if $done (i32.ge_s (local.get $i) (local.get $rows)))
        (local.set $err (i32.or (local.get $err)
          (call $get (local.get $q) (local.get $i) (i32.const 1) (i32.const 12100) (i32.const 40))))
        (f32.store (i32.const 12104) (f32.add (f32.load (i32.const 12104)) (f32.const 1)))
        (local.set $err (i32.or (local.get $err)
          (call $set (local.get $q) (local.get $i) (i32.const 1) (i32.const 12100) (i32.const 40))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $next)))
    (i32.store (i32.const 6100) (local.get $q))
    (i32.store (i32.const 6104) (local.get $rows))
    (i32.store (i32.const 6108) (local.get $err)))

  ;; 6112: a get on the view bound in an earlier call
  (func (export "get_from_earlier_stage")
    (i32.store (i32.const 6112)
      (call $get (i32.load (i32.const 6100)) (i32.const 0) (i32.const 1) (i32.const 12100) (i32.const 40))))

  ;; 6116: a get bound in this call, but after a flush
  (func (export "get_after_flush")
    (local $q i32)
    (local.set $q (call $query))
    (drop (call $bind (local.get $q)))
    (drop (call $flush (i32.const 8192) (i32.const 0)))
    (i32.store (i32.const 6116)
      (call $get (local.get $q) (i32.const 0) (i32.const 1) (i32.const 12100) (i32.const 40))))
)
"#.to_owned()
}

#[test]
fn guest_queries_and_moves_its_cubes() {
    use terobit_v1_abi::ecs::direct::{DIRECT_OK, DIRECT_STALE_VIEW};

    let mut g = Guest::from_wat(&mover());
    g.call("_terobit_v1_main");
    g.end_of_stage();
    assert_eq!(g.status(), CommandStatus::OK);
    // not the module's, so never a row
    let host = g.world.spawn(Transform::default()).id();

    let cubes: Vec<Entity> = (0..3)
        .filter_map(|n| g.handles().resolve(popped(n), &g.world))
        .collect();
    assert_eq!(cubes.len(), 3);
    let heights = |g: &Guest| -> Vec<[f32; 3]> {
        cubes
            .iter()
            .filter_map(|e| translation(&g.world, *e))
            .collect()
    };

    for lifted in [1.0, 2.0] {
        g.call("move");
        assert_eq!(g.read_i32(6104), 3, "rows");
        assert_eq!(g.read_i32(6108), DIRECT_OK, "get and set codes");
        g.end_of_stage();
        assert_eq!(
            heights(&g),
            vec![[0.0, lifted, 0.0], [2.0, lifted, 0.0], [4.0, lifted, 0.0]]
        );
    }
    assert_eq!(g.read_i32(6100), 0, "one query, registered once");
    assert_eq!(translation(&g.world, host), Some([0.0; 3]));

    g.call("get_from_earlier_stage");
    assert_eq!(g.read_i32(6112), DIRECT_STALE_VIEW);
    g.call("get_after_flush");
    assert_eq!(g.read_i32(6116), DIRECT_STALE_VIEW);
    assert_eq!(g.store.data().queries().len(), 1);
}

/// Header of the WAT mirror guest's one mirror (`Write<Transform>`).
const MIRROR_HEADER: usize = 16384;

/// [`mover`] plus a mirror: `main` registers and mirrors `Write<Transform>`,
/// `lift` adds 1 to every row's y and marks it dirty. The reserve export
/// hands out fixed regions for up to 64 rows, or traps when `$trap` is set.
fn mirror_mover() -> String {
    let base = mover();
    let extra = format!(
        r#"
  (global $trap (mut i32) (i32.const 0))
  (func (export "set_trap") (global.set $trap (i32.const 1)))

  ;; capacity, handles 20000, data 24000, dirty 23000; 64 rows at most
  (func (export "_terobit_v1_mirror_reserve") (param $q i32) (param $rows i32) (result i32)
    (if (global.get $trap) (then unreachable))
    (if (i32.gt_u (local.get $rows) (i32.const 64)) (then (return (i32.const -1))))
    (i32.store (i32.const {MIRROR_HEADER}) (local.get $rows))
    (i32.store offset=4 (i32.const {MIRROR_HEADER}) (i32.const 20000))
    (i32.store offset=52 (i32.const {MIRROR_HEADER}) (i32.const 24000))
    (i32.store offset=56 (i32.const {MIRROR_HEADER}) (i32.const 23000))
    (i32.const 0))

  ;; 6200: mirror_register's code
  (func (export "register_mirror")
    (i32.store offset=8 (i32.const {MIRROR_HEADER}) (i32.const 1))
    (i32.store (i32.const 6200) (call $mirror_register (call $query) (i32.const {MIRROR_HEADER}))))

  (func (export "lift")
    (local $i i32) (local $at i32)
    (block $done
      (loop $next
        (br_if $done (i32.ge_u (local.get $i) (i32.load offset=16 (i32.const {MIRROR_HEADER}))))
        (local.set $at (i32.add (i32.const 24004) (i32.mul (local.get $i) (i32.const 40))))
        (f32.store (local.get $at) (f32.add (f32.load (local.get $at)) (f32.const 1)))
        (i64.store (i32.const 23000)
          (i64.or (i64.load (i32.const 23000))
            (i64.shl (i64.const 1) (i64.extend_i32_u (local.get $i)))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $next))))
"#
    );
    // imports go first, the rest before the module's closing paren
    let import =
        r#"(import "terobit_v1" "set" (func $set (param i32 i32 i32 i32 i32) (result i32)))"#;
    let base = base.replace(
        import,
        &format!(
            r#"{import}
  (import "terobit_v1" "mirror_register" (func $mirror_register (param i32 i32) (result i32)))"#
        ),
    );
    base.rfind(')').map_or_else(
        || panic!("mover has no closing paren"),
        |end| format!("{}{}\n)\n", &base[..end], extra),
    )
}

#[test]
fn guest_mirrors_and_moves_its_cubes() {
    use terobit_v1_abi::ecs::mirror::MirrorHeader;

    let mut g = Guest::from_wat(&mirror_mover());
    g.call("_terobit_v1_main");
    g.end_of_stage();
    g.call("register_mirror");
    assert_eq!(g.read_i32(6200), 0, "mirror_register");
    let host = g.world.spawn(Transform::default()).id();

    let cubes: Vec<Entity> = (0..3)
        .filter_map(|n| g.handles().resolve(popped(n), &g.world))
        .collect();
    assert_eq!(cubes.len(), 3);
    let heights = |g: &Guest| -> Vec<f32> {
        cubes
            .iter()
            .filter_map(|e| translation(&g.world, *e).map(|t| t[1]))
            .collect()
    };
    let header = |g: &mut Guest| -> MirrorHeader {
        bytemuck::pod_read_unaligned(&g.memory()[MIRROR_HEADER..MIRROR_HEADER + 52])
    };
    // registering synced right away
    assert_eq!(header(&mut g).len, 3);

    for lifted in [1.0, 2.0, 3.0] {
        g.stage("lift");
        assert_eq!(heights(&g), vec![lifted; 3]);
        let h = header(&mut g);
        assert_eq!((h.writeback_code, h.written, h.rejected), (0, 3, 0));
    }
    assert_eq!(translation(&g.world, host), Some([0.0; 3]));

    // a host write reaches the mirror at the next sync
    if let Some(mut t) = g.world.get_mut::<Transform>(cubes[0]) {
        t.translation.y = 10.0;
    }
    g.stage("lift");
    let mut got = heights(&g);
    got.sort_by(f32::total_cmp);
    assert_eq!(got, vec![4.0, 4.0, 11.0]);
}

#[test]
fn a_trapping_reserve_is_an_error() {
    let mut g = Guest::from_wat(&mirror_mover());
    g.call("set_trap");
    g.call("_terobit_v1_main");
    g.end_of_stage();
    let func = match g
        .instance
        .get_typed_func::<(), ()>(&mut g.store, "register_mirror")
    {
        Ok(f) => f,
        Err(e) => panic!("no register_mirror: {e:?}"),
    };
    let result = with_world(&mut g.store, &mut g.world, |store| func.call(store, ()));
    assert!(result.is_err(), "the trap in reserve propagates");
}

/// A guest with only a handle pool and `contacts_export`, normally a contact
/// notice buffer at 1024 (or wherever `set_contacts_ptr` moves it).
fn contacts_guest(contacts_export: &str) -> Guest {
    Guest::from_wat(&format!(
        r#"
(module
  (memory (export "memory") 1)
  (global $contacts (mut i32) (i32.const 1024))
  (func (export "_terobit_v1_handle_pool_ptr") (result i32) (i32.const 32768))
  (func (export "set_contacts_ptr") (param i32) (global.set $contacts (local.get 0)))
  {contacts_export}
)
"#
    ))
}

const CONTACTS_AT: usize = 1024;

fn queue_contacts(g: &mut Guest, n: u32) {
    for slot in 0..n {
        g.store.data_mut().contacts.push(ContactEvent {
            kind: CONTACT_STOPPED,
            flags: CONTACT_REMOVED,
            this: Handle {
                slot,
                generation: 2,
            },
            other: NULL_HANDLE,
            point: [0.0; 3],
            normal: [0.0; 3],
        });
    }
}

fn contact_notices(g: &mut Guest) -> ContactNotices {
    bytemuck::pod_read_unaligned(&g.memory()[CONTACTS_AT..CONTACTS_AT + CONTACT_NOTICES_LEN])
}

#[test]
fn contact_notices_are_written_before_a_stage_even_without_despawn_notices() {
    let mut g = contacts_guest(
        r#"(func (export "_terobit_v1_contact_notices_ptr") (result i32) (global.get $contacts))"#,
    );
    let total = CONTACT_NOTICE_CAPACITY as u32 + 3;
    queue_contacts(&mut g, total);

    deliver_notices(&g.instance, &mut g.store, &mut g.world);
    let first = contact_notices(&mut g);
    assert_eq!(first.count as usize, CONTACT_NOTICE_CAPACITY);
    assert_eq!(first.overflow, 1);
    assert_eq!(first.events[0].this.slot, 0);

    deliver_notices(&g.instance, &mut g.store, &mut g.world);
    let second = contact_notices(&mut g);
    assert_eq!((second.count, second.overflow), (3, 0));
    assert_eq!(second.events[2].this.slot, total - 1);

    deliver_notices(&g.instance, &mut g.store, &mut g.world);
    assert_eq!(contact_notices(&mut g), ContactNotices::EMPTY);
}

#[test]
fn a_contact_buffer_that_doesnt_fit_keeps_them_queued_and_does_not_trap() {
    let mut g = contacts_guest(
        r#"(func (export "_terobit_v1_contact_notices_ptr") (result i32) (global.get $contacts))"#,
    );
    queue_contacts(&mut g, 2);
    let set = match g
        .instance
        .get_typed_func::<i32, ()>(&mut g.store, "set_contacts_ptr")
    {
        Ok(f) => f,
        Err(e) => panic!("no setter: {e:?}"),
    };
    // past the end, wrapping, and a buffer that runs one byte off the end
    for ptr in [-1, -8, 65_536 - CONTACT_NOTICES_LEN as i32 + 1, 65_536] {
        if let Err(e) = set.call(&mut g.store, ptr) {
            panic!("setter trapped: {e:?}");
        }
        deliver_notices(&g.instance, &mut g.store, &mut g.world);
        assert_eq!(g.store.data().contacts().len(), 2);
    }
    // a buffer that ends exactly at the end of memory is fine
    if let Err(e) = set.call(&mut g.store, 65_536 - CONTACT_NOTICES_LEN as i32) {
        panic!("setter trapped: {e:?}");
    }
    deliver_notices(&g.instance, &mut g.store, &mut g.world);
    assert!(g.store.data().contacts().is_empty());
}

#[test]
fn a_trapping_contact_export_keeps_them_queued_and_a_missing_one_drops_them() {
    let mut g = contacts_guest(
        r#"(func (export "_terobit_v1_contact_notices_ptr") (result i32) unreachable)"#,
    );
    queue_contacts(&mut g, 2);
    deliver_notices(&g.instance, &mut g.store, &mut g.world);
    assert_eq!(g.store.data().contacts().len(), 2);

    // the wrong signature is no export the host can use
    for export in [
        "",
        r#"(func (export "_terobit_v1_contact_notices_ptr") (param i32) (result i32) (i32.const 0))"#,
        r#"(global (export "_terobit_v1_contact_notices_ptr") i32 (i32.const 1024))"#,
    ] {
        let mut g = contacts_guest(export);
        queue_contacts(&mut g, 2);
        deliver_notices(&g.instance, &mut g.store, &mut g.world);
        assert!(g.store.data().contacts().is_empty(), "{export}");
    }
}
