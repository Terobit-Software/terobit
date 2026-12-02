//! Command buffer, despawn notice and render tests. Each test drives one
//! module's [`HostState`] against a bare [`World`] through [`Harness`].

#![allow(
    clippy::cast_possible_truncation,
    reason = "test/bench/fuzz values are small, fixed fixtures"
)]

use bevy::{
    ecs::{entity::Entity, world::World},
    transform::components::Transform,
};
use terobit_v1_abi::{
    commands::{CommandStatus, DESPAWN, INSERT, REMOVE, SPAWN},
    ecs::components::transform::{self, TRANSFORM_COMPONENT_ID},
    handles::{Handle, HANDLE_POOL_CAPACITY, HANDLE_POOL_LEN},
};

use crate::{
    commands::{apply_buffer, sync_and_apply, GuestCommand, ParsedBuffer},
    handles::{HandleTable, SlotState},
    owned::{on_module_owned_removed, ModuleDespawnLog},
    HostState,
};

mod atomic;
mod commands;
mod contacts;
mod direct;
mod fuzz;
mod loader;
mod mirror;
mod notices;
mod pack;
mod physics;
mod queries;
mod render;
mod stages;
mod wasm;
mod watchdog;

const POOL_PTR: u32 = 0;

/// One module's host state, its guest memory (just the handle pool) and a
/// world with the despawn observer, like the plugin sets up.
struct Harness {
    world: World,
    state: HostState,
    memory: Vec<u8>,
}

impl Harness {
    fn new() -> Self {
        Self::on(World::new())
    }

    /// A harness whose world also has time and physics, ticked with
    /// [`Harness::tick`].
    fn with_physics() -> Self {
        let mut app = bevy::app::App::new();
        app.add_plugins((
            bevy::time::TimePlugin,
            runtime_physics::PhysicsPlugin::default(),
        ));
        app.update();
        // the schedules and observers are in the world, so they come along
        Self::on(std::mem::take(app.world_mut()))
    }

    /// Runs `n` physics ticks.
    fn tick(&mut self, n: u32) {
        for _ in 0..n {
            self.world.run_schedule(bevy::app::FixedUpdate);
        }
    }

    fn on(mut world: World) -> Self {
        world.init_resource::<ModuleDespawnLog>();
        world.add_observer(on_module_owned_removed);
        world.add_observer(crate::owned::on_foreign_held_removed);
        world.init_resource::<crate::contacts::ContactRouting>();
        world.add_observer(crate::contacts::on_owned_collider_removed);
        crate::mirror::journal::observe_structure(&mut world);
        let mut state = HostState::new();
        state.handles.set_pool_ptr(Some(POOL_PTR));
        let mut memory = vec![0; HANDLE_POOL_LEN];
        state.handles.service_pool(&mut memory);
        Self {
            world,
            state,
            memory,
        }
    }

    fn table(&self) -> &HandleTable {
        &self.state.handles
    }

    fn pool_count(&self) -> u32 {
        u32::from_le_bytes([
            self.memory[0],
            self.memory[1],
            self.memory[2],
            self.memory[3],
        ])
    }

    /// Pops the top handle from the guest's pool, the way the SDK does.
    fn take(&mut self) -> Handle {
        let count = self.pool_count() - 1;
        self.memory[0..4].copy_from_slice(&count.to_le_bytes());
        self.pool_entry(count as usize)
    }

    /// A handle still sitting in the pool.
    fn pool_entry(&self, index: usize) -> Handle {
        let at = 4 + index * 8;
        let mut bytes = [0; 8];
        bytes.copy_from_slice(&self.memory[at..at + 8]);
        Handle::from_le_bytes(bytes)
    }

    fn apply(&mut self, records: &[GuestCommand]) -> CommandStatus {
        sync_and_apply(&mut self.world, &mut self.memory, &mut self.state, records)
    }

    fn apply_parsed(&mut self, parsed: &ParsedBuffer) -> CommandStatus {
        apply_buffer(&mut self.world, &mut self.memory, &mut self.state, parsed)
    }

    /// Spawns one entity with `components`, asserting it was applied.
    fn spawn(&mut self, components: &[u8]) -> (Handle, Entity) {
        let handle = self.take();
        let status = self.apply(&[spawn_record(handle, components)]);
        assert_eq!(status, CommandStatus::OK);
        self.table().resolve(handle, &self.world).map_or_else(
            || panic!("spawned handle {handle:?} did not resolve"),
            |entity| (handle, entity),
        )
    }

    fn entity_count(&self) -> u32 {
        self.world.entities().count_spawned()
    }

    /// Handles queued for notices, oldest first.
    fn queued_notices(&self) -> Vec<Handle> {
        self.state.notices.iter().copied().collect()
    }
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
    component(TRANSFORM_COMPONENT_ID, t)
}

fn component<T: bytemuck::Pod>(id: u32, value: T) -> Vec<u8> {
    let data = bytemuck::bytes_of(&value);
    let mut out = id.to_le_bytes().to_vec();
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
    out
}

/// The handle `handle`'s slot moved on to after being freed.
fn next_generation(handle: Handle) -> Handle {
    Handle {
        slot: handle.slot,
        generation: handle.generation + 1,
    }
}

/// Live slots that aren't in the pool or bound: handles that leaked.
fn assert_no_reserved(h: &Harness, bound: u32) {
    assert_eq!(
        h.table().live(),
        HANDLE_POOL_CAPACITY as u32 + bound,
        "reserved handles leaked"
    );
}

#[allow(dead_code)]
fn is_bound(h: &Harness, handle: Handle) -> bool {
    matches!(h.table().state(handle), Some(SlotState::Bound(_)))
}
