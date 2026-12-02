//! the module physics stages and the physics step together, as the core
//! plugins put them: the order inside a tick, a pre-physics command reaching
//! the same tick's step, and the frame info under physics' tick rate and cap

#![allow(
    clippy::cast_possible_truncation,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]

use std::time::Duration;

use bevy::{
    app::{App, FixedUpdate},
    ecs::{prelude::*, schedule::IntoScheduleConfigs},
    time::{Fixed, Time, TimePlugin, TimeUpdateStrategy},
    transform::components::Transform,
};
use runtime_consts::physics::MAX_PHYSICS_TICKS_PER_FRAME;
use runtime_physics::{
    PhysicsBody, PhysicsCollider, PhysicsSettings, PhysicsSystems, PhysicsWorld,
};
use runtime_sandbox::{
    bench_support::{
        self, load_module, module_memory,
        probe::{self, Record, POST_RENDER, PRE_PHYSICS, PRE_RENDER},
        with_module_state, write_module_memory,
    },
    owned::ModuleOwned,
    RuntimeSandboxPlugin, SandboxSystems,
};
use terobit_v1_abi::{
    commands::{INSERT, SPAWN},
    ecs::components::{
        body::{self, BODY_KIND_DYNAMIC, RIGID_BODY_COMPONENT_ID},
        collider::{self, COLLIDER_COMPONENT_ID, COLLIDER_SHAPE_SPHERE},
        transform::{self, TRANSFORM_COMPONENT_ID},
    },
    handles::{Handle, HANDLE_LEN},
};

use crate::{PhysicsPlugin, RuntimeStageOrderPlugin};

/// time, the sandbox with one probe module, physics, and the order between
/// them, with the clock started
fn app() -> App {
    let mut app = App::new();
    app.add_plugins((
        TimePlugin,
        RuntimeSandboxPlugin,
        PhysicsPlugin::default(),
        RuntimeStageOrderPlugin,
    ));
    load_module(app.world_mut(), "probe", &probe::wat(0).into_bytes());
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::ZERO));
    app.update();
    app
}

fn frame(app: &mut App, delta: Duration) {
    app.insert_resource(TimeUpdateStrategy::ManualDuration(delta));
    app.update();
}

fn tick_length(app: &App) -> Duration {
    app.world().resource::<Time<Fixed>>().timestep()
}

fn records(app: &mut App) -> Vec<Record> {
    probe::records(&module_memory(app.world_mut(), 0))
}

#[derive(Resource, Default)]
struct Order(Vec<&'static str>);

fn mark(name: &'static str) -> impl FnMut(ResMut<Order>) {
    move |mut order: ResMut<Order>| order.0.push(name)
}

#[test]
fn a_tick_runs_pre_physics_sync_in_step_sync_out_post_physics() {
    let mut app = app();
    app.init_resource::<Order>();
    app.add_systems(
        FixedUpdate,
        (
            mark("pre-physics").in_set(SandboxSystems::PrePhysics),
            mark("sync in").in_set(PhysicsSystems::SyncIn),
            mark("step").in_set(PhysicsSystems::Step),
            mark("sync out").in_set(PhysicsSystems::SyncOut),
            mark("post-physics").in_set(SandboxSystems::PostPhysics),
        ),
    );
    // three ticks in one frame
    let three = tick_length(&app) * 3;
    frame(&mut app, three);
    let tick = ["pre-physics", "sync in", "step", "sync out", "post-physics"];
    assert_eq!(app.world().resource::<Order>().0, tick.repeat(3));
}

/// the bytes of one INSERT of a Transform at `translation` on `handle`
fn insert_transform(handle: [u8; 8], translation: [f32; 3]) -> Vec<u8> {
    let value = transform::Transform {
        translation,
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    };
    let data = bytemuck::bytes_of(&value);
    let mut payload = handle.to_vec();
    payload.extend_from_slice(&TRANSFORM_COMPONENT_ID.to_le_bytes());
    payload.extend_from_slice(&(data.len() as u32).to_le_bytes());
    payload.extend_from_slice(data);
    let mut record = INSERT.to_le_bytes().to_vec();
    record.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    record.extend_from_slice(&payload);
    record
}

#[test]
fn a_pre_physics_command_reaches_the_same_ticks_step() {
    let mut app = app();
    // the host gives the module's entity a body
    let entity = with_module_state(app.world_mut(), 0, |world, state| {
        bench_support::spawn_owned(world, state, 1, |_| {
            (
                PhysicsBody::dynamic(),
                PhysicsCollider::sphere(0.5).unwrap(),
                Transform::from_xyz(0.0, 10.0, 0.0),
            )
        })
    })
    .unwrap()[0];
    let one = tick_length(&app);
    frame(&mut app, one);
    let handle = app.world().get::<ModuleOwned>(entity).unwrap().handle;

    // the next pre-physics moves it to y = 50
    let command = insert_transform(handle.to_le_bytes(), [0.0, 50.0, 0.0]);
    submit(&mut app, &command);
    frame(&mut app, one);

    // one tick ran: the command was applied before its SyncIn, so rapier
    // teleported the body and stepped it from there, not from y = 10
    let physics = app.world().resource::<PhysicsWorld>();
    let body = physics
        .rapier()
        .bodies
        .get(physics.body_handle(entity).unwrap())
        .unwrap();
    let y = body.translation().y;
    assert!(y <= 50.0 && y > 49.9, "{y}");
    let drawn = app.world().get::<Transform>(entity).unwrap().translation.y;
    assert_eq!(drawn, y);
}

/// one component record
fn record<T: bytemuck::Pod>(id: u32, value: T) -> Vec<u8> {
    let data = bytemuck::bytes_of(&value);
    let mut out = id.to_le_bytes().to_vec();
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
    out
}

/// pops a handle off the probe's pool, the way the SDK does
fn take_handle(app: &mut App) -> Handle {
    let memory = module_memory(app.world_mut(), 0);
    let at = probe::POOL_AT;
    let count = u32::from_le_bytes(memory[at..at + 4].try_into().unwrap());
    assert!(count > 0, "the pool is empty");
    let entry = at + 4 + (count as usize - 1) * HANDLE_LEN;
    let handle = Handle::from_le_bytes(memory[entry..entry + HANDLE_LEN].try_into().unwrap());
    assert!(write_module_memory(
        app.world_mut(),
        0,
        probe::POOL_AT,
        &(count - 1).to_le_bytes()
    ));
    handle
}

/// queues `command` for the probe's next stage
fn submit(app: &mut App, command: &[u8]) {
    assert!(write_module_memory(
        app.world_mut(),
        0,
        probe::COMMANDS_AT,
        command
    ));
    let len = (command.len() as u32).to_le_bytes();
    assert!(write_module_memory(
        app.world_mut(),
        0,
        probe::SUBMIT_AT,
        &len
    ));
}

#[test]
fn a_body_spawned_in_pre_physics_is_stepped_in_the_same_tick() {
    let mut app = app();
    let handle = take_handle(&mut app);
    let mut payload = handle.to_le_bytes().to_vec();
    payload.extend(record(
        TRANSFORM_COMPONENT_ID,
        transform::Transform {
            translation: [0.0, 10.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
        },
    ));
    payload.extend(record(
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
    payload.extend(record(
        COLLIDER_COMPONENT_ID,
        collider::Collider {
            shape: COLLIDER_SHAPE_SPHERE,
            size: [0.5, 0.0, 0.0],
            density: 1.0,
            friction: 0.5,
            restitution: 0.0,
            sensor: 0,
            memberships: u32::MAX,
            filter: u32::MAX,
            report_events: 0,
        },
    ));
    let mut command = SPAWN.to_le_bytes().to_vec();
    command.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    command.extend(payload);
    submit(&mut app, &command);

    // one tick: the spawn applied after pre-physics, SyncIn made the body,
    // and the step moved it
    let one = tick_length(&app);
    frame(&mut app, one);
    let entity = app
        .world_mut()
        .query::<(Entity, &ModuleOwned)>()
        .iter(app.world())
        .find(|(_, owned)| owned.handle == handle)
        .map(|(entity, _)| entity)
        .unwrap();
    let physics = app.world().resource::<PhysicsWorld>();
    let body = physics
        .rapier()
        .bodies
        .get(physics.body_handle(entity).unwrap())
        .unwrap();
    assert!(body.translation().y < 10.0, "{}", body.translation().y);
    assert!(body.linvel().y < 0.0);
}

#[test]
fn frame_info_follows_the_tick_rate_and_the_cap() {
    let mut app = app();
    // a stall: physics caps the frame at four ticks
    let from = records(&mut app).len();
    frame(&mut app, Duration::from_secs(1));
    let recs: Vec<_> = records(&mut app)[from..]
        .iter()
        .filter(|r| r.stage != POST_RENDER)
        .copied()
        .collect();
    let ticks = recs.iter().filter(|r| r.stage == PRE_PHYSICS).count() as u32;
    assert_eq!(ticks, MAX_PHYSICS_TICKS_PER_FRAME);
    let sixtieth = (Duration::from_secs(1) / 60).as_secs_f64();
    for record in &recs {
        assert_eq!(record.info.ticks_this_frame, ticks);
        assert_eq!(record.info.fixed_delta_secs, sixtieth);
    }
    // the game slowed down: the frame's delta is the four ticks
    assert_eq!(
        recs[0].info.delta_secs,
        (Duration::from_secs(1) / 60 * 4).as_secs_f64()
    );

    // a new rate from the realm applies to the next frame's ticks
    app.world_mut().resource_mut::<PhysicsSettings>().tick_rate = 120;
    let from = records(&mut app).len();
    frame(&mut app, Duration::from_millis(30));
    let recs: Vec<_> = records(&mut app)[from..]
        .iter()
        .filter(|r| r.stage != POST_RENDER)
        .copied()
        .collect();
    let ticks = recs.iter().filter(|r| r.stage == PRE_PHYSICS).count() as u32;
    let hundred_twentieth = (Duration::from_secs(1) / 120).as_secs_f64();
    assert!(ticks >= 3, "{ticks}");
    for record in &recs {
        assert_eq!(record.info.ticks_this_frame, ticks);
        assert_eq!(record.info.fixed_delta_secs, hundred_twentieth);
    }
    let render = recs.last().unwrap();
    assert_eq!(render.stage, PRE_RENDER);
    assert_eq!(
        render.info.tick,
        u64::from(MAX_PHYSICS_TICKS_PER_FRAME + ticks)
    );
}
