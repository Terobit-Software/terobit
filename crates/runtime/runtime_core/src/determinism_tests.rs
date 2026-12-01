//! a recorded scene through the whole stack: a wasm module, the sandbox,
//! the stage order and physics, as the core plugins put them together. the
//! module plays a script: it spawns a fixed ground and a pile of cubes that
//! report contacts, pushes some with impulses on set ticks, despawns and
//! respawns others, and raycasts down through the pile. it logs every hit
//! and every contact notice it is handed.
//!
//! the state hash covers every module entity's `Transform` and
//! `PhysicsVelocity` (by handle) and the module's hit and contact logs. it
//! must be the same for two runs in one process, and for two separate
//! processes of the same test binary.
//!
//! only the same build on the same machine is covered: physics is server
//! authoritative, so cross-platform determinism isn't a goal (see
//! docs/PHYSICS.md, "Determinism")

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]

use bevy::{
    app::{App, FixedUpdate},
    ecs::{entity::Entity, world::World},
    time::TimePlugin,
    transform::components::Transform,
};
use runtime_physics::PhysicsVelocity;
use runtime_sandbox::{
    RuntimeSandboxPlugin,
    bench_support::{is_poisoned, load_module, module_memory},
    owned::ModuleOwned,
};
use terobit_v1_abi::{
    ecs::{
        components::{
            body::{self, BODY_KIND_DYNAMIC, RIGID_BODY_COMPONENT_ID},
            collider::{self, COLLIDER_COMPONENT_ID, COLLIDER_SHAPE_CUBOID},
            force::{self, EXTERNAL_IMPULSE_COMPONENT_ID},
            transform::{self, TRANSFORM_COMPONENT_ID},
            velocity::{self, VELOCITY_COMPONENT_ID},
        },
        physics::{QUERY_HIT_LEN, QueryRequest},
    },
    endpoints,
    handles::Handle,
    notices::{CONTACT_EVENT_LEN, CONTACT_NOTICES_LEN},
};

use crate::{PhysicsPlugin, RuntimeStageOrderPlugin};

/// ticks the scene runs
const TICKS: u32 = 240;
/// cubes in the pile
const CUBES: u32 = 24;

// the guest's memory
const POOL_AT: usize = 1024;
const STATUS_AT: usize = 4096;
const NOTICES_AT: usize = 4608;
const COMMANDS_AT: usize = 8192;
const HANDLES_AT: usize = 24_576;
const CONTACTS_AT: usize = 28_672;
const HITS_AT: usize = 36_864;
const HIT_CAPACITY: usize = 32;
const SCRIPT_COUNT_AT: usize = 40_960;
const SCRIPT_AT: usize = 40_964;
const DATA_AT: usize = 49_152;
const HIT_LOG_COUNT_AT: usize = 81_920;
const HIT_LOG_AT: usize = 81_924;
const HIT_LOG_CAPACITY: usize = 512;
const CONTACT_LOG_COUNT_AT: usize = 131_072;
const CONTACT_LOG_AT: usize = 131_076;
const CONTACT_LOG_CAPACITY: usize = 4_096;
const PAGES: usize = (CONTACT_LOG_AT + CONTACT_LOG_CAPACITY * CONTACT_EVENT_LEN).div_ceil(65_536);

/// what a script entry does
const SPAWN: u32 = 0;
const INSERT: u32 = 1;
const DESPAWN: u32 = 2;
const RAYCAST_ALL: u32 = 3;

/// one script entry: on pre-physics of `tick`, `op` on handle slot `slot`
/// with the `len` bytes at `data` (component records, or a query request)
struct Entry {
    tick: u32,
    op: u32,
    slot: u32,
    data: Vec<u8>,
}

fn record<T: bytemuck::Pod>(id: u32, value: T) -> Vec<u8> {
    let bytes = bytemuck::bytes_of(&value);
    let mut out = id.to_le_bytes().to_vec();
    out.extend((bytes.len() as u32).to_le_bytes());
    out.extend(bytes);
    out
}

fn at(translation: [f32; 3]) -> Vec<u8> {
    record(
        TRANSFORM_COMPONENT_ID,
        transform::Transform {
            translation,
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
        },
    )
}

fn cuboid(half: [f32; 3], report_events: u32) -> Vec<u8> {
    record(
        COLLIDER_COMPONENT_ID,
        collider::Collider {
            shape: COLLIDER_SHAPE_CUBOID,
            size: half,
            density: 1.0,
            friction: 0.5,
            restitution: 0.1,
            sensor: 0,
            memberships: u32::MAX,
            filter: u32::MAX,
            report_events,
        },
    )
}

fn cube(translation: [f32; 3]) -> Vec<u8> {
    let mut data = at(translation);
    data.extend(record(
        RIGID_BODY_COMPONENT_ID,
        body::RigidBody {
            kind: BODY_KIND_DYNAMIC,
            gravity_scale: 1.0,
            linear_damping: 0.0,
            angular_damping: 0.0,
            locked_axes: 0,
            ccd: 0,
            can_sleep: 1,
        },
    ));
    data.extend(cuboid([0.5; 3], 1));
    data.extend(record(
        VELOCITY_COMPONENT_ID,
        velocity::Velocity {
            linear: [0.0; 3],
            angular: [0.0; 3],
        },
    ));
    data
}

fn impulse(linear: [f32; 3]) -> Vec<u8> {
    record(
        EXTERNAL_IMPULSE_COMPONENT_ID,
        force::ExternalImpulse {
            linear,
            angular: [0.0, linear[0] * 0.1, 0.0],
        },
    )
}

fn down_from(x: f32, z: f32) -> Vec<u8> {
    bytemuck::bytes_of(&QueryRequest {
        position: [x, 30.0, z],
        rotation: [0.0, 0.0, 0.0, 1.0],
        direction: [0.0, -1.0, 0.0],
        max_distance: 50.0,
        shape: 0,
        size: [0.0; 3],
        memberships: u32::MAX,
        filter: u32::MAX,
        flags: 0,
        exclude: Handle::default(),
    })
    .to_vec()
}

/// the scene, tick by tick
fn script() -> Vec<Entry> {
    let mut script = Vec::new();
    let mut ground = at([0.0, -0.5, 0.0]);
    ground.extend(cuboid([20.0, 0.5, 20.0], 0));
    script.push(Entry {
        tick: 1,
        op: SPAWN,
        slot: 0,
        data: ground,
    });
    // a loose pile: four layers of a 3 x 2 grid, a little apart so it
    // topples
    for i in 0..CUBES {
        let (x, z, layer) = (i % 3, (i / 3) % 2, i / 6);
        script.push(Entry {
            tick: 1,
            op: SPAWN,
            slot: 1 + i,
            data: cube([
                (layer as f32).mul_add(0.15, (x as f32).mul_add(1.1, -1.1)),
                (layer as f32).mul_add(1.2, 1.0),
                (z as f32).mul_add(1.1, -0.5),
            ]),
        });
    }
    for (tick, slots, push) in [
        (30, 1..6, [3.0, 4.0, 0.0]),
        (120, 11..16, [-2.0, 6.0, 1.5]),
        (170, 16..19, [0.0, 2.0, -5.0]),
    ] {
        for slot in slots {
            script.push(Entry {
                tick,
                op: INSERT,
                slot,
                data: impulse(push),
            });
        }
    }
    for slot in 6..11 {
        script.push(Entry {
            tick: 90,
            op: DESPAWN,
            slot,
            data: Vec::new(),
        });
        script.push(Entry {
            tick: 91,
            op: SPAWN,
            slot,
            data: cube([slot as f32 - 8.0, 6.0, 2.0]),
        });
    }
    for tick in [60, 120, 180, 239] {
        for (x, z) in [(0.0, 0.0), (1.1, 0.6), (-1.0, -0.4)] {
            script.push(Entry {
                tick,
                op: RAYCAST_ALL,
                slot: 0,
                data: down_from(x, z),
            });
        }
    }
    script.sort_by_key(|entry| entry.tick);
    script
}

/// the script as a data segment: the count, `tick, op, slot, data, len`
/// entries, and their data at `DATA_AT`
fn script_segments(script: &[Entry]) -> String {
    let mut table = (script.len() as u32).to_le_bytes().to_vec();
    let mut data = Vec::new();
    for entry in script {
        for v in [
            entry.tick,
            entry.op,
            entry.slot,
            (DATA_AT + data.len()) as u32,
            entry.data.len() as u32,
        ] {
            table.extend(v.to_le_bytes());
        }
        data.extend(&entry.data);
    }
    assert!(
        DATA_AT + data.len() < HIT_LOG_COUNT_AT,
        "the script's data fits"
    );
    let escape = |bytes: &[u8]| {
        bytes.iter().fold(String::new(), |mut out, b| {
            let _ = std::fmt::Write::write_fmt(&mut out, format_args!("\\{b:02x}"));
            out
        })
    };
    format!(
        "(data (i32.const {SCRIPT_COUNT_AT}) \"{}\")\n  (data (i32.const {DATA_AT}) \"{}\")",
        escape(&table),
        escape(&data)
    )
}

/// the guest: plays the script on pre-physics, logs contact notices on
/// post-physics
fn guest() -> String {
    let segments = script_segments(&script());
    let hit_len = QUERY_HIT_LEN;
    let event_len = CONTACT_EVENT_LEN;
    format!(
        r#"(module
  (import "terobit_v1" "raycast_all" (func $raycast_all (param i32 i32 i32) (result i32)))
  (memory (export "memory") {PAGES})
  {segments}
  (global $len (mut i32) (i32.const 0))
  (global $tick (mut i32) (i32.const 0))
  (global $cursor (mut i32) (i32.const 0))
  (func (export "{pool}") (result i32) (i32.const {POOL_AT}))
  (func (export "{status}") (result i32) (i32.const {STATUS_AT}))
  (func (export "{notices}") (result i32) (i32.const {NOTICES_AT}))
  (func (export "{contacts}") (result i32) (i32.const {CONTACTS_AT}))
  (func (export "{commands}") (result i32) (i32.const {COMMANDS_AT}))
  (func (export "{commands_len}") (result i32) (global.get $len))
  (func (export "{commands_clear}") (global.set $len (i32.const 0)))
  (func (export "{main}"))

  ;; the handle in slot $slot
  (func $handle (param $slot i32) (result i32)
    (i32.add (i32.const {HANDLES_AT}) (i32.mul (local.get $slot) (i32.const 8))))

  ;; appends a record: opcode, payload of the slot's handle then $len bytes at $data
  (func $append (param $opcode i32) (param $slot i32) (param $data i32) (param $n i32)
    (local $at i32)
    (local.set $at (i32.add (i32.const {COMMANDS_AT}) (global.get $len)))
    (i32.store (local.get $at) (local.get $opcode))
    (i32.store (i32.add (local.get $at) (i32.const 4)) (i32.add (local.get $n) (i32.const 8)))
    (i64.store (i32.add (local.get $at) (i32.const 8)) (i64.load (call $handle (local.get $slot))))
    (memory.copy (i32.add (local.get $at) (i32.const 16)) (local.get $data) (local.get $n))
    (global.set $len (i32.add (global.get $len) (i32.add (local.get $n) (i32.const 16)))))

  ;; takes the top handle from the pool into slot $slot
  (func $pop (param $slot i32)
    (local $count i32)
    (local.set $count (i32.sub (i32.load (i32.const {POOL_AT})) (i32.const 1)))
    (i32.store (i32.const {POOL_AT}) (local.get $count))
    (i64.store (call $handle (local.get $slot))
      (i64.load (i32.add (i32.const {pool_entries}) (i32.mul (local.get $count) (i32.const 8))))))

  ;; runs the request at $data and logs every hit it returns
  (func $raycast (param $data i32)
    (local $n i32) (local $logged i32)
    (local.set $n (call $raycast_all (local.get $data) (i32.const {HITS_AT}) (i32.const {hits_len})))
    (if (i32.lt_s (local.get $n) (i32.const 0)) (then (unreachable)))
    (local.set $logged (i32.load (i32.const {HIT_LOG_COUNT_AT})))
    (if (i32.le_u (i32.add (local.get $logged) (local.get $n)) (i32.const {HIT_LOG_CAPACITY})) (then
      (memory.copy
        (i32.add (i32.const {HIT_LOG_AT}) (i32.mul (local.get $logged) (i32.const {hit_len})))
        (i32.const {HITS_AT})
        (i32.mul (local.get $n) (i32.const {hit_len})))
      (i32.store (i32.const {HIT_LOG_COUNT_AT}) (i32.add (local.get $logged) (local.get $n))))))

  (func (export "{pre_physics}")
    (local $entry i32) (local $op i32) (local $slot i32) (local $data i32) (local $n i32)
    (global.set $tick (i32.add (global.get $tick) (i32.const 1)))
    (block $done (loop $next
      (br_if $done (i32.ge_u (global.get $cursor) (i32.load (i32.const {SCRIPT_COUNT_AT}))))
      (local.set $entry (i32.add (i32.const {SCRIPT_AT}) (i32.mul (global.get $cursor) (i32.const 20))))
      (br_if $done (i32.ne (i32.load (local.get $entry)) (global.get $tick)))
      (local.set $op (i32.load (i32.add (local.get $entry) (i32.const 4))))
      (local.set $slot (i32.load (i32.add (local.get $entry) (i32.const 8))))
      (local.set $data (i32.load (i32.add (local.get $entry) (i32.const 12))))
      (local.set $n (i32.load (i32.add (local.get $entry) (i32.const 16))))
      (if (i32.eq (local.get $op) (i32.const {SPAWN})) (then
        (call $pop (local.get $slot))
        (call $append (i32.const 0) (local.get $slot) (local.get $data) (local.get $n))))
      (if (i32.eq (local.get $op) (i32.const {INSERT})) (then
        (call $append (i32.const 2) (local.get $slot) (local.get $data) (local.get $n))))
      (if (i32.eq (local.get $op) (i32.const {DESPAWN})) (then
        (call $append (i32.const 1) (local.get $slot) (local.get $data) (i32.const 0))))
      (if (i32.eq (local.get $op) (i32.const {RAYCAST_ALL})) (then
        (call $raycast (local.get $data))))
      (global.set $cursor (i32.add (global.get $cursor) (i32.const 1)))
      (br $next))))

  (func (export "{post_physics}")
    (local $n i32) (local $logged i32)
    (local.set $n (i32.load (i32.const {CONTACTS_AT})))
    (local.set $logged (i32.load (i32.const {CONTACT_LOG_COUNT_AT})))
    (if (i32.le_u (i32.add (local.get $logged) (local.get $n)) (i32.const {CONTACT_LOG_CAPACITY})) (then
      (memory.copy
        (i32.add (i32.const {CONTACT_LOG_AT}) (i32.mul (local.get $logged) (i32.const {event_len})))
        (i32.const {first_event})
        (i32.mul (local.get $n) (i32.const {event_len})))
      (i32.store (i32.const {CONTACT_LOG_COUNT_AT}) (i32.add (local.get $logged) (local.get $n))))))
)"#,
        pool = endpoints::HANDLE_POOL_PTR_ENDPOINT,
        status = endpoints::COMMAND_STATUS_PTR_ENDPOINT,
        notices = endpoints::DESPAWN_NOTICES_PTR_ENDPOINT,
        contacts = endpoints::CONTACT_NOTICES_PTR_ENDPOINT,
        commands = endpoints::COMMANDS_PTR_ENDPOINT,
        commands_len = endpoints::COMMANDS_LEN_ENDPOINT,
        commands_clear = endpoints::COMMANDS_CLEAR_ENDPOINT,
        main = endpoints::MAIN_ENTRYPOINT,
        pre_physics = endpoints::PRE_PHYSICS_ENTRYPOINT,
        post_physics = endpoints::POST_PHYSICS_ENTRYPOINT,
        pool_entries = POOL_AT + 4,
        hits_len = HIT_CAPACITY * QUERY_HIT_LEN,
        first_event = CONTACTS_AT + 12,
    )
}

const _: () = assert!(CONTACTS_AT + CONTACT_NOTICES_LEN <= HITS_AT);

fn u32_at(memory: &[u8], at: usize) -> usize {
    memory
        .get(at..at + 4)
        .and_then(|b| b.try_into().ok())
        .map_or_default(u32::from_le_bytes) as usize
}

/// what one run of the scene ended with
struct Outcome {
    hash: String,
    hits: usize,
    contacts: usize,
    entities: usize,
}

/// plays the scene once, from a fresh app
fn play() -> Outcome {
    let mut app = App::new();
    app.add_plugins((
        TimePlugin,
        RuntimeSandboxPlugin,
        PhysicsPlugin::default(),
        RuntimeStageOrderPlugin,
    ));
    load_module(app.world_mut(), "scene", &guest().into_bytes());
    app.update();
    for _ in 0..TICKS {
        app.world_mut().run_schedule(FixedUpdate);
    }
    assert_eq!(is_poisoned(app.world(), 0), Some(false), "the guest ran");

    let mut hasher = blake3::Hasher::new();
    let world: &mut World = app.world_mut();
    let mut owned: Vec<(Handle, Entity)> = world
        .query::<(Entity, &ModuleOwned)>()
        .iter(world)
        .map(|(entity, owned)| (owned.handle, entity))
        .collect();
    owned.sort_by_key(|(handle, _)| (handle.slot, handle.generation));
    for (handle, entity) in &owned {
        hasher.update(&handle.to_le_bytes());
        if let Some(t) = world.get::<Transform>(*entity) {
            for v in t
                .translation
                .to_array()
                .into_iter()
                .chain(t.rotation.to_array())
            {
                hasher.update(&v.to_bits().to_le_bytes());
            }
        }
        if let Some(v) = world.get::<PhysicsVelocity>(*entity) {
            for x in v.linear().into_iter().chain(v.angular()) {
                hasher.update(&x.to_bits().to_le_bytes());
            }
        }
    }
    let memory = module_memory(world, 0);
    let hits = u32_at(&memory, HIT_LOG_COUNT_AT);
    let contacts = u32_at(&memory, CONTACT_LOG_COUNT_AT);
    hasher.update(&memory[HIT_LOG_AT..HIT_LOG_AT + hits * QUERY_HIT_LEN]);
    hasher.update(&memory[CONTACT_LOG_AT..CONTACT_LOG_AT + contacts * CONTACT_EVENT_LEN]);
    Outcome {
        hash: hasher.finalize().to_hex().to_string(),
        hits,
        contacts,
        entities: owned.len(),
    }
}

/// printed by the child process for [`two_processes_hash_the_same`]
const PREFIX: &str = "recorded scene hash: ";

#[test]
fn the_scene_does_what_the_script_says() {
    let outcome = play();
    // the ground and every cube, the respawned ones included
    assert_eq!(outcome.entities, 1 + CUBES as usize);
    assert!(outcome.hits > 0, "the raycasts hit");
    // landings, the pushes and the despawns all touch or part
    assert!(outcome.contacts > CUBES as usize, "{}", outcome.contacts);
}

#[test]
fn two_runs_in_one_process_hash_the_same() {
    let first = play().hash;
    let second = play().hash;
    assert_eq!(first, second);
}

/// run by [`two_processes_hash_the_same`] in a process of its own
#[test]
#[ignore = "the child half of two_processes_hash_the_same"]
fn print_the_recorded_scene_hash() {
    println!("{PREFIX}{}", play().hash);
}

/// the hash a separate process of this test binary prints
fn hash_in_a_child() -> String {
    let exe = std::env::current_exe().unwrap_or_else(|e| panic!("no test binary: {e}"));
    let output = std::process::Command::new(exe)
        .args([
            "--exact",
            "determinism_tests::print_the_recorded_scene_hash",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .output()
        .unwrap_or_else(|e| panic!("can't run the test binary: {e}"));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "the child failed: {stdout}");
    // libtest prints the test's name on the same line first
    stdout
        .lines()
        .find_map(|line| line.split_once(PREFIX))
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .map_or_else(
            || panic!("the child printed no hash: {stdout}"),
            str::to_owned,
        )
}

#[test]
fn two_processes_hash_the_same() {
    let here = play().hash;
    let first = hash_in_a_child();
    let second = hash_in_a_child();
    assert_eq!(first, second, "two processes");
    assert_eq!(first, here, "a process and this one");
}
